/**
 * @typedef {"queued"|"dispatch-uncertain"|"running"|"stopping"|"closed"} Phase
 * @typedef {"none"|"unreviewed"|"accepted"|"rejected"} ResultState
 * @typedef {{id:string,workspaceId:string,workspaceEpoch:string,phase:Phase,cancelRequested:boolean,resultState:ResultState}} Run
 * @typedef {{schema:1,revision:number,workspaces:Array<{id:string,workspaceEpoch:string,title:string}>,selectedWorkspaceId:string|null,runs:Run[],capabilities:{runtime:boolean,teams:boolean}}} HostSnapshot
 * @typedef {{invoke:(command:"get_snapshot"|"queue_run"|"request_cancel",payload:object)=>Promise<unknown>}} NativeBridge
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
export function queueAllowed(s){return s?.capabilities?.teams===true&&s.workspaces.some(w=>w.id===s.selectedWorkspaceId)}
export function cancellationAllowed(s,r){return s.capabilities.teams===true&&!r.cancelRequested&&r.phase==="queued"&&s.runs.some(item=>item.id===r.id&&item.workspaceId===r.workspaceId&&item.workspaceEpoch===r.workspaceEpoch&&item.phase===r.phase&&item.cancelRequested===r.cancelRequested)}
/** Construct adapter only for a genuine injected native bridge. Never substitute a local fake. */
export function createBridge(host){
  if(!host||typeof host.invoke!=="function")return null;
  const invoke=host.invoke.bind(host);
  const snapshot=async()=>validateSnapshot(await invoke("get_snapshot",{}));
  async function mutate(s,command,scope,confirmed,extra={}){
    // Never repeat a possibly admitted mutation. Require newer actual scoped
    // state before updating the display, even after successful command ack.
    await invoke(command,{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,...extra});
    const next=await snapshot();
    if(next.revision<=s.revision||!next.workspaces.some(w=>w.id===scope.id&&w.workspaceEpoch===scope.workspaceEpoch)||!confirmed(next))throw Error("native outcome unconfirmed");
    return next;
  }
  return {
    snapshot,
    async queue(s){
      s=validateSnapshot(s);
      if(!queueAllowed(s))throw Error("queue unavailable");
      const scope=s.workspaces.find(w=>w.id===s.selectedWorkspaceId);
      const known=new Set(s.runs.map(r=>r.id));
      return mutate(s,"queue_run",scope,next=>next.runs.some(r=>!known.has(r.id)&&r.workspaceId===scope.id&&r.workspaceEpoch===scope.workspaceEpoch&&r.phase==="queued"&&!r.cancelRequested));
    },
    async cancel(s,runId){
      s=validateSnapshot(s);
      const r=s.runs.find(item=>item.id===runId);
      if(!r||!cancellationAllowed(s,r))throw Error("cancel unavailable");
      return mutate(s,"request_cancel",{id:r.workspaceId,workspaceEpoch:r.workspaceEpoch},next=>next.runs.some(item=>item.id===r.id&&item.workspaceId===r.workspaceId&&item.workspaceEpoch===r.workspaceEpoch&&item.phase==="closed"&&item.cancelRequested&&item.resultState==="none"),{runId:r.id});
    }
  }
}
