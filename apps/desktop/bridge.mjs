/**
 * @typedef {"queued"|"dispatch-uncertain"|"running"|"stopping"|"closed"} Phase
 * @typedef {"none"|"unreviewed"|"accepted"|"rejected"} ResultState
 * @typedef {{id:string,workspaceId:string,workspaceEpoch:string,phase:Phase,cancelRequested:boolean,resultState:ResultState}} Run
 * @typedef {{schema:1,revision:number,workspaces:Array<{id:string,workspaceEpoch:string,title:string}>,selectedWorkspaceId:string|null,runs:Run[],capabilities:{runtime:boolean,teams:boolean}}} HostSnapshot
 * @typedef {{invoke:(command:"get_snapshot"|"request_cancel",payload:object)=>Promise<unknown>}} NativeBridge
 */
const record=x=>x!==null&&typeof x==="object"&&!Array.isArray(x);
const u64=x=>typeof x==="string"&&/^(0|[1-9][0-9]{0,19})$/.test(x)&&BigInt(x)<=18446744073709551615n;
const validId=x=>u64(x)&&x!=="0";
const validTitle=x=>typeof x==="string"&&x.length<=256;
const invalid=()=>{throw Error("invalid native snapshot")};
/** @returns {HostSnapshot} */
export function validateSnapshot(s){
  if(!record(s)||s.schema!==1||!Number.isSafeInteger(s.revision)||s.revision<0||!Array.isArray(s.workspaces)||s.workspaces.length>1000||!Array.isArray(s.runs)||s.runs.length>10000||!record(s.capabilities)||typeof s.capabilities.runtime!=="boolean"||typeof s.capabilities.teams!=="boolean")invalid();
  const workspaceIds=new Map(),runIds=new Set();
  for(const w of s.workspaces){if(!record(w)||!validId(w.id)||workspaceIds.has(w.id)||!validId(w.workspaceEpoch)||!validTitle(w.title))invalid();workspaceIds.set(w.id,w.workspaceEpoch)}
  if(s.selectedWorkspaceId!==null&&!workspaceIds.has(s.selectedWorkspaceId))invalid();
  for(const r of s.runs){if(!record(r)||!validId(r.id)||runIds.has(r.id)||(!workspaceIds.has(r.workspaceId)||workspaceIds.get(r.workspaceId)!==r.workspaceEpoch)||!["queued","dispatch-uncertain","running","stopping","closed"].includes(r.phase)||typeof r.cancelRequested!=="boolean"||!["none","unreviewed","accepted","rejected"].includes(r.resultState))invalid();runIds.add(r.id)}
  // Copy only known fields; never expose incidental host metadata to view.
  return {schema:1,revision:s.revision,workspaces:s.workspaces.map(w=>({id:w.id,workspaceEpoch:w.workspaceEpoch,title:w.title})),selectedWorkspaceId:s.selectedWorkspaceId,runs:s.runs.map(r=>({id:r.id,workspaceId:r.workspaceId,workspaceEpoch:r.workspaceEpoch,phase:r.phase,cancelRequested:r.cancelRequested,resultState:r.resultState})),capabilities:{runtime:s.capabilities.runtime,teams:s.capabilities.teams}};
}
export function cancellationAllowed(s,r){return s.capabilities.teams===true&&!r.cancelRequested&&["queued","running"].includes(r.phase)&&s.runs.some(item=>item.id===r.id&&item.workspaceId===r.workspaceId&&item.workspaceEpoch===r.workspaceEpoch&&item.phase===r.phase&&item.cancelRequested===r.cancelRequested)}
/** Construct adapter only for a genuine injected native bridge. Never substitute a local fake. */
export function createBridge(host){
  if(!host||typeof host.invoke!=="function")return null;
  const invoke=host.invoke.bind(host);
  return {
    async snapshot(){return validateSnapshot(await invoke("get_snapshot",{}))},
    async cancel(s,runId){
      const r=s.runs.find(item=>item.id===runId);
      if(!r||!cancellationAllowed(s,r))throw Error("cancel unavailable");
      // No automatic retry; acknowledgement must be followed by a real snapshot.
      await invoke("request_cancel",{workspaceId:r.workspaceId,workspaceEpoch:r.workspaceEpoch,runId:r.id,expectedRevision:s.revision});
      return validateSnapshot(await invoke("get_snapshot",{}));
    }
  }
}
