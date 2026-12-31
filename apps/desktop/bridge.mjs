/**
 * @typedef {"queued"|"dispatch-uncertain"|"running"|"stopping"|"closed"} Phase
 * @typedef {"none"|"unreviewed"|"accepted"|"rejected"} ResultState
 * @typedef {{id:string,workspaceId:string,workspaceEpoch:string,phase:Phase,cancelRequested:boolean,resultState:ResultState}} Run
 * @typedef {{schema:1,revision:number,workspaces:Array<{id:string,workspaceEpoch:string,title:string}>,selectedWorkspaceId:string|null,runs:Run[],capabilities:{runtime:boolean,teams:boolean,workspaces?:boolean,transcript?:boolean}}} HostSnapshot
 * @typedef {{invoke:(command:"get_snapshot"|"queue_run"|"request_cancel"|"create_workspace"|"select_workspace"|"read_transcript"|"append_user_message",payload:object)=>Promise<unknown>}} NativeBridge
 */
const record=x=>x!==null&&typeof x==="object"&&!Array.isArray(x);
const u64=x=>typeof x==="string"&&/^(0|[1-9][0-9]{0,19})$/.test(x)&&BigInt(x)<=18446744073709551615n;
const validId=x=>u64(x)&&x!=="0";
const validTitle=x=>typeof x==="string"&&x.length<=256;
const invalid=()=>{throw Error("invalid native snapshot")};
/** @returns {HostSnapshot} */
export function validateSnapshot(s){
  if(!record(s)||s.schema!==1||!Number.isSafeInteger(s.revision)||s.revision<0||!Array.isArray(s.workspaces)||s.workspaces.length>1000||!Array.isArray(s.runs)||s.runs.length>10000||!record(s.capabilities)||typeof s.capabilities.runtime!=="boolean"||typeof s.capabilities.teams!=="boolean"||("workspaces" in s.capabilities&&typeof s.capabilities.workspaces!=="boolean")||("transcript" in s.capabilities&&typeof s.capabilities.transcript!=="boolean"))invalid();
  const workspaceIds=new Map(),runIds=new Set();
  for(const w of s.workspaces){if(!record(w)||!validId(w.id)||workspaceIds.has(w.id)||!validId(w.workspaceEpoch)||!validTitle(w.title))invalid();workspaceIds.set(w.id,w.workspaceEpoch)}
  if(s.selectedWorkspaceId!==null&&!workspaceIds.has(s.selectedWorkspaceId))invalid();
  for(const r of s.runs){if(!record(r)||!validId(r.id)||runIds.has(r.id)||(!workspaceIds.has(r.workspaceId)||workspaceIds.get(r.workspaceId)!==r.workspaceEpoch)||!["queued","dispatch-uncertain","running","stopping","closed"].includes(r.phase)||typeof r.cancelRequested!=="boolean"||!["none","unreviewed","accepted","rejected"].includes(r.resultState))invalid();runIds.add(r.id)}
  // Copy only known fields; never expose incidental host metadata to view.
  return {schema:1,revision:s.revision,workspaces:s.workspaces.map(w=>({id:w.id,workspaceEpoch:w.workspaceEpoch,title:w.title})),selectedWorkspaceId:s.selectedWorkspaceId,runs:s.runs.map(r=>({id:r.id,workspaceId:r.workspaceId,workspaceEpoch:r.workspaceEpoch,phase:r.phase,cancelRequested:r.cancelRequested,resultState:r.resultState})),capabilities:{runtime:s.capabilities.runtime,teams:s.capabilities.teams,...("workspaces" in s.capabilities?{workspaces:s.capabilities.workspaces}:{}),...("transcript" in s.capabilities?{transcript:s.capabilities.transcript}:{})}};
}
export const workspaceManagementAllowed=s=>s?.capabilities?.workspaces===true;
export function workspaceTitle(value){
  if(typeof value!=="string")throw Error("invalid workspace title");
  // Rust trim also includes U+0085; use both sets before host validation.
  const title=value.replace(/^[\s\u0085]+|[\s\u0085]+$/gu,"");
  if(!title||title.length>256||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(title))throw Error("invalid workspace title");
  return title;
}
export function selectAllowed(s,id){return workspaceManagementAllowed(s)&&id!==s.selectedWorkspaceId&&s.workspaces.some(w=>w.id===id)}
export function queueAllowed(s){return s?.capabilities?.teams===true&&s.workspaces.some(w=>w.id===s.selectedWorkspaceId)}
export function cancellationAllowed(s,r){return s.capabilities.teams===true&&!r.cancelRequested&&r.phase==="queued"&&s.runs.some(item=>item.id===r.id&&item.workspaceId===r.workspaceId&&item.workspaceEpoch===r.workspaceEpoch&&item.phase===r.phase&&item.cancelRequested===r.cancelRequested)}
const utf8=new TextEncoder();
export const transcriptTextBytes=value=>utf8.encode(value).length;
export function transcriptText(value){
  if(typeof value!=="string"||!value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu,"")||value.includes("\0")||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value)||transcriptTextBytes(value)>2000)throw Error("invalid transcript text");
  return value;
}
export function transcriptScope(s){
  if(s?.capabilities?.transcript!==true)return null;
  return s.workspaces.find(w=>w.id===s.selectedWorkspaceId)??null;
}
const validRevision=x=>Number.isSafeInteger(x)&&x>=0;
export function validateTranscriptPage(page,s,after,limit,prior=[]){
  const scope=transcriptScope(s);
  if(!scope||!validRevision(after)||after>s.revision||!Number.isInteger(limit)||limit<1||limit>100||
    !record(page)||page.workspaceId!==scope.id||page.workspaceEpoch!==scope.workspaceEpoch||page.revision!==s.revision||
    !Array.isArray(page.entries)||page.entries.length>limit||!Array.isArray(prior)||(prior.at(-1)?.revision??0)!==after)throw Error("invalid transcript page");
  const ids=new Set(),users=new Set(),replied=new Set();let last=0;
  function check(e){
    if(!record(e)||!validId(e.id)||ids.has(e.id)||!validRevision(e.revision)||e.revision<=last||e.revision>s.revision)throw Error("invalid transcript entry");
    transcriptText(e.text);
    if(e.role==="user"&&e.replyTo===null)users.add(e.id);
    else if(e.role==="assistant"&&validId(e.replyTo)&&users.has(e.replyTo)&&!replied.has(e.replyTo))replied.add(e.replyTo);
    else throw Error("invalid transcript role or reply");
    ids.add(e.id);last=e.revision;
    return {id:e.id,revision:e.revision,role:e.role,replyTo:e.replyTo,text:e.text};
  }
  for(const e of prior)check(e);
  const entries=page.entries.map(check);
  if(page.nextAfterRevision!==null&&(entries.length!==limit||page.nextAfterRevision!==last||last<=after))throw Error("invalid transcript cursor");
  return {workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,revision:s.revision,entries,nextAfterRevision:page.nextAfterRevision};
}
export function validateTranscriptReceipt(receipt,s){
  const scope=transcriptScope(s);
  if(!scope||!record(receipt)||receipt.workspaceId!==scope.id||receipt.workspaceEpoch!==scope.workspaceEpoch||
    !validId(receipt.messageId)||!validRevision(receipt.revision)||receipt.revision!==s.revision+1)throw Error("invalid transcript receipt");
  return {workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,messageId:receipt.messageId,revision:receipt.revision};
}
/** Construct adapter only for a genuine injected native bridge. Never substitute a local fake. */
export function createBridge(host){
  if(!host||typeof host.invoke!=="function")return null;
  const invoke=host.invoke.bind(host);
  const snapshot=async()=>validateSnapshot(await invoke("get_snapshot",{}));
  async function mutate(s,command,payload,confirmed){
    // Never repeat a possibly admitted mutation. Require newer actual scoped
    // state before updating the display, even after successful command ack.
    await invoke(command,{...payload,expectedRevision:s.revision});
    const next=await snapshot();
    if(next.revision<=s.revision||!confirmed(next))throw Error("native outcome unconfirmed");
    return next;
  }
  return {
    snapshot,
    async readTranscript(s,after=0,limit=100,prior=[]){
      s=validateSnapshot(s);const scope=transcriptScope(s);
      if(!scope||!validRevision(after)||after>s.revision||!Number.isInteger(limit)||limit<1||limit>100||(prior.at(-1)?.revision??0)!==after)throw Error("transcript page unavailable");
      const page=await invoke("read_transcript",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,afterRevision:after,limit});
      return validateTranscriptPage(page,s,after,limit,prior);
    },
    async appendUserMessage(s,text){
      s=validateSnapshot(s);const scope=transcriptScope(s);
      if(!scope)throw Error("transcript append unavailable");
      const receipt=await invoke("append_user_message",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,text:transcriptText(text)});
      return validateTranscriptReceipt(receipt,s);
    },
    async createWorkspace(s,value){
      s=validateSnapshot(s);
      if(!workspaceManagementAllowed(s))throw Error("workspace creation unavailable");
      const title=workspaceTitle(value),known=new Set(s.workspaces.map(w=>w.id));
      return mutate(s,"create_workspace",{title},next=>next.workspaces.some(w=>!known.has(w.id)&&w.title===title));
    },
    async selectWorkspace(s,id){
      s=validateSnapshot(s);
      if(!selectAllowed(s,id))throw Error("workspace selection unavailable");
      const scope=s.workspaces.find(w=>w.id===id);
      return mutate(s,"select_workspace",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch},next=>next.selectedWorkspaceId===scope.id&&next.workspaces.some(w=>w.id===scope.id&&w.workspaceEpoch===scope.workspaceEpoch));
    },
    async queue(s){
      s=validateSnapshot(s);
      if(!queueAllowed(s))throw Error("queue unavailable");
      const scope=s.workspaces.find(w=>w.id===s.selectedWorkspaceId);
      const known=new Set(s.runs.map(r=>r.id));
      return mutate(s,"queue_run",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch},next=>next.runs.some(r=>!known.has(r.id)&&r.workspaceId===scope.id&&r.workspaceEpoch===scope.workspaceEpoch&&r.phase==="queued"&&!r.cancelRequested));
    },
    async cancel(s,runId){
      s=validateSnapshot(s);
      const r=s.runs.find(item=>item.id===runId);
      if(!r||!cancellationAllowed(s,r))throw Error("cancel unavailable");
      return mutate(s,"request_cancel",{workspaceId:r.workspaceId,workspaceEpoch:r.workspaceEpoch,runId:r.id},next=>next.runs.some(item=>item.id===r.id&&item.workspaceId===r.workspaceId&&item.workspaceEpoch===r.workspaceEpoch&&item.phase==="closed"&&item.cancelRequested&&item.resultState==="none"));
    }
  }
}
