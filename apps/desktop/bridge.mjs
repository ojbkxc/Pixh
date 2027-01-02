import {manualLifecycleProjection,manualLifecycleStatus,manualTaskMutable,manualTransitionPayload,manualTransitionReceiptMatches} from "./team-manual-lifecycle.mjs";
/**
 * @typedef {"queued"|"dispatch-uncertain"|"running"|"stopping"|"closed"} Phase
 * @typedef {"none"|"unreviewed"|"accepted"|"rejected"} ResultState
 * @typedef {{id:string,workspaceId:string,workspaceEpoch:string,phase:Phase,cancelRequested:boolean,resultState:ResultState}} Run
 * @typedef {{schema:1,revision:number,workspaces:Array<{id:string,workspaceEpoch:string,title:string}>,selectedWorkspaceId:string|null,runs:Run[],capabilities:{runtime:boolean,teams:boolean,workspaces?:boolean,transcript?:boolean,teamCatalog?:boolean}}} HostSnapshot
 * @typedef {{invoke:(command:"get_snapshot"|"queue_run"|"request_cancel"|"create_workspace"|"select_workspace"|"read_transcript"|"append_user_message"|"get_team_catalog_capabilities"|"read_team_catalog"|"edit_team_catalog",payload:object)=>Promise<unknown>}} NativeBridge
 */
const record=x=>x!==null&&typeof x==="object"&&!Array.isArray(x);
const u64=x=>typeof x==="string"&&/^(0|[1-9][0-9]{0,19})$/.test(x)&&BigInt(x)<=18446744073709551615n;
const validId=x=>u64(x)&&x!=="0";
const validTitle=x=>typeof x==="string"&&x.length<=256;
const invalid=()=>{throw Error("invalid native snapshot")};
/** @returns {HostSnapshot} */
export function validateSnapshot(s){
  if(s?.capabilities && Object.hasOwn(s.capabilities,"piSession") &&
    (typeof s.capabilities.piSession!=="boolean" || (s.capabilities.piSession && s.capabilities.modelSetup!==true)))invalid();
  if(s?.capabilities && Object.hasOwn(s.capabilities,"modelListing") &&
    (typeof s.capabilities.modelListing!=="boolean" ||
      (s.capabilities.modelListing && s.capabilities.modelLocalTransport!==true)))invalid();
  if(!record(s)||s.schema!==1||!Number.isSafeInteger(s.revision)||s.revision<0||!Array.isArray(s.workspaces)||s.workspaces.length>1000||!Array.isArray(s.runs)||s.runs.length>10000||!record(s.capabilities)||typeof s.capabilities.runtime!=="boolean"||typeof s.capabilities.teams!=="boolean"||("workspaces" in s.capabilities&&typeof s.capabilities.workspaces!=="boolean")||("transcript" in s.capabilities&&typeof s.capabilities.transcript!=="boolean")||("transcriptWindow" in s.capabilities&&typeof s.capabilities.transcriptWindow!=="boolean")||(s.capabilities.transcriptWindow===true&&(s.capabilities.transcript!==true||s.capabilities.modelSetup!==true))||("teamCatalog" in s.capabilities&&typeof s.capabilities.teamCatalog!=="boolean")||("modelSetup" in s.capabilities&&typeof s.capabilities.modelSetup!=="boolean")||("modelRecovery" in s.capabilities&&typeof s.capabilities.modelRecovery!=="boolean")||("modelLocalTransport" in s.capabilities&&typeof s.capabilities.modelLocalTransport!=="boolean")||(s.capabilities.modelLocalTransport===true&&(s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true))||("modelDisconnect" in s.capabilities&&typeof s.capabilities.modelDisconnect!=="boolean")||("modelDiscovery" in s.capabilities&&typeof s.capabilities.modelDiscovery!=="boolean")||(s.capabilities.modelDiscovery===true&&(s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true||s.capabilities.modelLocalTransport!==true))||("modelProfileLifecycle" in s.capabilities&&typeof s.capabilities.modelProfileLifecycle!=="boolean")||(s.capabilities.modelProfileLifecycle===true&&(s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true))||("projectReadOnly" in s.capabilities&&typeof s.capabilities.projectReadOnly!=="boolean")||("projectMetadata" in s.capabilities&&typeof s.capabilities.projectMetadata!=="boolean")||(s.capabilities.projectReadOnly===true&&s.capabilities.projectMetadata===true)||("projectOwnedArea" in s.capabilities&&typeof s.capabilities.projectOwnedArea!=="boolean")||(s.capabilities.projectOwnedArea===true&&(s.capabilities.projectReadOnly!==true||s.capabilities.projectMetadata===true))||("teamExecutionActions" in s.capabilities&&typeof s.capabilities.teamExecutionActions!=="boolean")||(s.capabilities.teamExecutionActions===true&&s.capabilities.teamExecutionSetup!==true)||("pluginManagement" in s.capabilities&&typeof s.capabilities.pluginManagement!=="boolean")||("teamExecutionWave" in s.capabilities&&typeof s.capabilities.teamExecutionWave!=="boolean")||(s.capabilities.teamExecutionWave===true&&(s.capabilities.teamExecutionActions!==true||s.capabilities.teamExecutionSetup!==true))||("teamExecutionSetup" in s.capabilities&&typeof s.capabilities.teamExecutionSetup!=="boolean")||(s.capabilities.teamExecutionSetup===true&&(s.capabilities.teamSetup!==true||s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true))||("teamSetup" in s.capabilities&&typeof s.capabilities.teamSetup!=="boolean")||("teamManualLifecycle" in s.capabilities&&typeof s.capabilities.teamManualLifecycle!=="boolean")||(s.capabilities.teamManualLifecycle===true&&s.capabilities.teamCatalog!==true)||(s.capabilities.teamSetup===true&&s.capabilities.modelSetup!==true)||(s.capabilities.teamSetup===true&&s.capabilities.teamCatalog===true&&s.capabilities.teamManualLifecycle!==true)||(s.capabilities.modelDisconnect===true&&s.capabilities.modelSetup!==true)||(s.capabilities.modelRecovery===true&&(s.capabilities.modelSetup!==true||s.capabilities.transcript!==true)))invalid();
  // This dynamic status is actor-owned, not inferred from generic run phases.
  if(s.capabilities.teamExecutionWave===true?
    typeof s.capabilities.teamWaveMutationBlocked!=="boolean":
    "teamWaveMutationBlocked" in s.capabilities)invalid();
  const c=s.capabilities;
  if("nativeLsp" in c&&typeof c.nativeLsp!=="boolean")invalid();
  for(const key of ["storageCompatibleV7Team","storageCompatibleV7ProjectInitial","projectTaskExecution","projectTaskMutationBlocked","projectTaskSetupAllowed","projectTaskRunIdle","projectTaskReactivationAllowed"])
    if(key in c&&typeof c[key]!=="boolean")invalid();
  if(c.storageCompatibleV7Team===true&&c.storageCompatibleV7ProjectInitial===true)invalid();
  if(c.storageCompatibleV7ProjectInitial===true&&c.teamExecutionWave===true)invalid();
  if(c.projectTaskExecution===true){
    if(c.storageCompatibleV7ProjectInitial!==true||c.projectReadOnly!==true||c.projectOwnedArea===true||c.projectMetadata===true||
      c.teamExecutionSetup!==true||c.modelSetup!==true||typeof c.projectTaskMutationBlocked!=="boolean"||
      typeof c.projectTaskSetupAllowed!=="boolean"||typeof c.projectTaskRunIdle!=="boolean"||typeof c.projectTaskReactivationAllowed!=="boolean"||
      c.projectTaskSetupAllowed&&!c.projectTaskRunIdle||c.projectTaskReactivationAllowed&&(c.projectTaskSetupAllowed||!c.projectTaskRunIdle||c.projectTaskMutationBlocked))invalid();
  }else if("projectTaskMutationBlocked" in c||"projectTaskSetupAllowed" in c||"projectTaskRunIdle" in c||"projectTaskReactivationAllowed" in c)invalid();
  const workspaceIds=new Map(),runIds=new Set();
  for(const w of s.workspaces){if(!record(w)||!validId(w.id)||workspaceIds.has(w.id)||!validId(w.workspaceEpoch)||!validTitle(w.title))invalid();workspaceIds.set(w.id,w.workspaceEpoch)}
  if(s.selectedWorkspaceId!==null&&!workspaceIds.has(s.selectedWorkspaceId))invalid();
  for(const r of s.runs){if(!record(r)||!validId(r.id)||runIds.has(r.id)||(!workspaceIds.has(r.workspaceId)||workspaceIds.get(r.workspaceId)!==r.workspaceEpoch)||!["queued","dispatch-uncertain","running","stopping","closed"].includes(r.phase)||typeof r.cancelRequested!=="boolean"||!["none","unreviewed","accepted","rejected"].includes(r.resultState))invalid();runIds.add(r.id)}
  // Copy only known fields; never expose incidental host metadata to view.
  return {schema:1,revision:s.revision,workspaces:s.workspaces.map(w=>({id:w.id,workspaceEpoch:w.workspaceEpoch,title:w.title})),selectedWorkspaceId:s.selectedWorkspaceId,runs:s.runs.map(r=>({id:r.id,workspaceId:r.workspaceId,workspaceEpoch:r.workspaceEpoch,phase:r.phase,cancelRequested:r.cancelRequested,resultState:r.resultState})),capabilities:{runtime:s.capabilities.runtime,teams:s.capabilities.teams,...("workspaces" in s.capabilities?{workspaces:s.capabilities.workspaces}:{}),...("transcript" in s.capabilities?{transcript:s.capabilities.transcript}:{}),...("transcriptWindow" in s.capabilities?{transcriptWindow:s.capabilities.transcriptWindow}:{}),...("teamCatalog" in s.capabilities?{teamCatalog:s.capabilities.teamCatalog}:{}),...("modelSetup" in s.capabilities?{modelSetup:s.capabilities.modelSetup}:{}),...("modelRecovery" in s.capabilities?{modelRecovery:s.capabilities.modelRecovery}:{}),...("piSession" in s.capabilities?{piSession:s.capabilities.piSession}:{}),...("modelListing" in s.capabilities?{modelListing:s.capabilities.modelListing}:{}),...("modelLocalTransport" in s.capabilities?{modelLocalTransport:s.capabilities.modelLocalTransport}:{}),...("modelDisconnect" in s.capabilities?{modelDisconnect:s.capabilities.modelDisconnect}:{}),...("modelDiscovery" in s.capabilities?{modelDiscovery:s.capabilities.modelDiscovery}:{}),...("modelProfileLifecycle" in s.capabilities?{modelProfileLifecycle:s.capabilities.modelProfileLifecycle}:{}),...("projectReadOnly" in s.capabilities?{projectReadOnly:s.capabilities.projectReadOnly}:{}),...("projectMetadata" in s.capabilities?{projectMetadata:s.capabilities.projectMetadata}:{}),...("projectOwnedArea" in s.capabilities?{projectOwnedArea:s.capabilities.projectOwnedArea}:{}),...("teamExecutionActions" in s.capabilities?{teamExecutionActions:s.capabilities.teamExecutionActions}:{}),...("pluginManagement" in s.capabilities?{pluginManagement:s.capabilities.pluginManagement}:{}),...("nativeLsp" in s.capabilities?{nativeLsp:s.capabilities.nativeLsp}:{}),...("teamExecutionWave" in s.capabilities?{teamExecutionWave:s.capabilities.teamExecutionWave}:{}),...("teamWaveMutationBlocked" in s.capabilities?{teamWaveMutationBlocked:s.capabilities.teamWaveMutationBlocked}:{}),...Object.fromEntries(["storageCompatibleV7Team","storageCompatibleV7ProjectInitial","projectTaskExecution","projectTaskMutationBlocked","projectTaskSetupAllowed","projectTaskRunIdle","projectTaskReactivationAllowed"].filter(key=>key in s.capabilities).map(key=>[key,s.capabilities[key]])),...("teamExecutionSetup" in s.capabilities?{teamExecutionSetup:s.capabilities.teamExecutionSetup}:{}),...("teamSetup" in s.capabilities?{teamSetup:s.capabilities.teamSetup}:{}),...("teamManualLifecycle" in s.capabilities?{teamManualLifecycle:s.capabilities.teamManualLifecycle}:{})}};
}
export const waveMutationBlocked=s=>s?.capabilities?.teamWaveMutationBlocked===true;
export const projectInitialMode=s=>s?.capabilities?.storageCompatibleV7ProjectInitial===true;
export const projectTaskMutationBlocked=s=>s?.capabilities?.projectTaskMutationBlocked===true;
export const projectSetupBlocked=s=>projectInitialMode(s)&&s?.capabilities?.projectTaskSetupAllowed!==true;
export const projectReactivationAllowed=s=>projectInitialMode(s)&&s?.capabilities?.projectTaskReactivationAllowed===true&&!projectTaskMutationBlocked(s);
const projectProviderReadBlocked=s=>projectSetupBlocked(s)&&!projectReactivationAllowed(s);
export const projectRunBlocked=s=>projectInitialMode(s)&&s?.capabilities?.projectTaskRunIdle!==true;
export const workspaceManagementAllowed=s=>s?.capabilities?.workspaces===true&&!projectInitialMode(s);
export function workspaceTitle(value){
  if(typeof value!=="string")throw Error("invalid workspace title");
  // Rust trim also includes U+0085; use both sets before host validation.
  const title=value.replace(/^[\s\u0085]+|[\s\u0085]+$/gu,"");
  if(!title||title.length>256||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(title))throw Error("invalid workspace title");
  return title;
}
export function selectAllowed(s,id){return !waveMutationBlocked(s)&&workspaceManagementAllowed(s)&&id!==s.selectedWorkspaceId&&s.workspaces.some(w=>w.id===id)}
export function queueAllowed(s){return !projectInitialMode(s)&&!waveMutationBlocked(s)&&s?.capabilities?.teams===true&&s.workspaces.some(w=>w.id===s.selectedWorkspaceId)}
export function cancellationAllowed(s,r){return !projectInitialMode(s)&&!waveMutationBlocked(s)&&s.capabilities.teams===true&&!r.cancelRequested&&r.phase==="queued"&&s.runs.some(item=>item.id===r.id&&item.workspaceId===r.workspaceId&&item.workspaceEpoch===r.workspaceEpoch&&item.phase===r.phase&&item.cancelRequested===r.cancelRequested)}
const utf8=new TextEncoder();
export const transcriptTextBytes=value=>utf8.encode(value).length;
export function transcriptText(value,body=false,role="user"){
  const max=body?(role==="assistant"?256*1024:64*1024):2000;
  if(typeof value!=="string"||!value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu,"")||value.includes("\0")||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value)||transcriptTextBytes(value)>max)throw Error("invalid transcript text");
  return value;
}
export function transcriptScope(s){
  if(s?.capabilities?.transcript!==true)return null;
  return s.workspaces.find(w=>w.id===s.selectedWorkspaceId)??null;
}
const validRevision=x=>Number.isSafeInteger(x)&&x>=0;
export function validateTranscriptPage(page,s,after,limit,prior=[],body=false){
  const scope=transcriptScope(s);
  if(!scope||!validRevision(after)||after>s.revision||!Number.isInteger(limit)||limit<1||limit>100||
    !record(page)||page.workspaceId!==scope.id||page.workspaceEpoch!==scope.workspaceEpoch||page.revision!==s.revision||
    !Array.isArray(page.entries)||page.entries.length>limit||!Array.isArray(prior)||(prior.at(-1)?.revision??0)!==after)throw Error("invalid transcript page");
  const ids=new Set(),users=new Set(),replied=new Set();let last=0;
  function check(e){
    if(!record(e)||!validId(e.id)||ids.has(e.id)||!validRevision(e.revision)||e.revision<=last||e.revision>s.revision)throw Error("invalid transcript entry");
    transcriptText(e.text,body,e.role);
    if(e.role==="user"&&e.replyTo===null)users.add(e.id);
    else if(e.role==="assistant"&&validId(e.replyTo)&&users.has(e.replyTo)&&!replied.has(e.replyTo))replied.add(e.replyTo);
    else throw Error("invalid transcript role or reply");
    ids.add(e.id);last=e.revision;
    return {id:e.id,revision:e.revision,role:e.role,replyTo:e.replyTo,text:e.text};
  }
  for(const e of prior)check(e);
  const entries=page.entries.map(check);
  const bytes=entries.reduce((total,e)=>total+transcriptTextBytes(e.text),0);
  if(body&&bytes>1024*1024)throw Error("invalid transcript page budget");
  // A body page may be short only because another maximum-size reply could
  // exceed the 1 MiB native page budget; an empty/nonadvancing page is invalid.
  if(page.nextAfterRevision!==null&&((entries.length!==limit&&(!body||bytes<=1024*1024-256*1024))||page.nextAfterRevision!==last||last<=after))throw Error("invalid transcript cursor");
  return {workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,revision:s.revision,entries,nextAfterRevision:page.nextAfterRevision};
}
/** A bounded native window carries the real latest identity separately from
 * an older-page cursor. Missing reply-user bodies never become fake rows. */
export function validateTranscriptWindow(page,s,before,limit,body=false){
  const scope=transcriptScope(s),error=()=>{throw Error("invalid native transcript window")};
  if(!scope||s.capabilities.transcriptWindow!==true||(before!==null&&(!validRevision(before)||before===0||before>s.revision))||
    !Number.isInteger(limit)||limit<1||limit>100||!exact(page,["workspaceId","workspaceEpoch","revision","entries","previousBeforeRevision","tail","priorUserRefs"])||
    page.workspaceId!==scope.id||page.workspaceEpoch!==scope.workspaceEpoch||page.revision!==s.revision||
    !Array.isArray(page.entries)||page.entries.length>limit||!Array.isArray(page.priorUserRefs)||page.priorUserRefs.length>page.entries.length)error();
  const reference=r=>exact(r,["id","revision"])&&validId(r.id)&&validRevision(r.revision)&&r.revision>0&&r.revision<=s.revision;
  if(page.tail!==null&&!reference(page.tail))error();
  const first=page.entries[0]?.revision,refs=new Map();let witnessRevision=0;
  for(const r of page.priorUserRefs){
    if(!reference(r)||r.revision>=first||r.revision<=witnessRevision||refs.has(r.id))error();
    refs.set(r.id,r);witnessRevision=r.revision;
  }
  const ids=new Set(),users=new Set(),used=new Set(),replied=new Set();let last=0;
  const entries=page.entries.map(e=>{
    if(!exact(e,["id","revision","role","replyTo","text"])||!validId(e.id)||ids.has(e.id)||refs.has(e.id)||
      !validRevision(e.revision)||e.revision<=last||e.revision>s.revision||(before!==null&&e.revision>=before))error();
    transcriptText(e.text,body,e.role);
    if(e.role==="user"&&e.replyTo===null)users.add(e.id);
    else if(e.role==="assistant"&&validId(e.replyTo)&&!replied.has(e.replyTo)&&(users.has(e.replyTo)||refs.has(e.replyTo))){
      replied.add(e.replyTo);if(refs.has(e.replyTo))used.add(e.replyTo);
    }else error();
    ids.add(e.id);last=e.revision;return {...e};
  });
  if(used.size!==refs.size)error();
  const bytes=entries.reduce((total,e)=>total+transcriptTextBytes(e.text),0);
  if(bytes>1024*1024)error();
  if(page.previousBeforeRevision!==null&&(!entries.length||page.previousBeforeRevision!==first||
    (entries.length!==limit&&(!body||bytes<=1024*1024-256*1024))))error();
  const tail=page.tail;
  if(before===null){
    if(entries.length?(!tail||tail.id!==entries.at(-1).id||tail.revision!==last):tail!==null)error();
  }else if(!tail||tail.revision<before||ids.has(tail.id)||refs.has(tail.id))error();
  return {...page,entries,tail:tail===null?null:{...tail},priorUserRefs:[...refs.values()].map(r=>({...r}))};
}
export function validateTranscriptReceipt(receipt,s){
  const scope=transcriptScope(s);
  if(!scope||!record(receipt)||receipt.workspaceId!==scope.id||receipt.workspaceEpoch!==scope.workspaceEpoch||
    !validId(receipt.messageId)||!validRevision(receipt.revision)||receipt.revision!==s.revision+1)throw Error("invalid transcript receipt");
  return {workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,messageId:receipt.messageId,revision:receipt.revision};
}
// Stage A only: durable catalog, never an execution/review capability.
export function teamCatalogScope(s){
  if(s?.capabilities?.teamCatalog!==true)return null;
  const w=s.workspaces.find(x=>x.id===s.selectedWorkspaceId);
  return w?{workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,expectedRevision:s.revision}:null;
}
const teamError=()=>{throw Error("invalid native team catalog")};
export function teamLabel(value,max){
  if(typeof value!=="string")teamError();
  const text=value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu,"");
  if(!text||text.length>max||/\p{Cc}/u.test(text)||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(text))teamError();
  return text;
}
export function teamDescription(value){
  if(typeof value!=="string"||value.includes("\0")||transcriptTextBytes(value)>1000||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value))teamError();
  return value;
}
function teamScopeMatch(value,scope,rev=scope.expectedRevision){
  return record(value)&&value.workspaceId===scope.workspaceId&&value.workspaceEpoch===scope.workspaceEpoch&&value.revision===rev;
}
export function validateTeamCapabilities(value,scope,manualEnabled=false){
  if(!scope||!teamScopeMatch(value,scope)||value.schema!==1||!record(value.capabilities)||value.capabilities.teamCatalog!==true||value.capabilities.teamExecution!==false||value.capabilities.teamReview!==false||
    ("teamManualLifecycle" in value.capabilities&&typeof value.capabilities.teamManualLifecycle!=="boolean")||
    (value.capabilities.teamManualLifecycle===true)!==manualEnabled)teamError();
}
export function validateTeamCatalog(value,scope,rev=scope.expectedRevision,manualEnabled=false){
  if(!teamScopeMatch(value,scope,rev)||!validRevision(rev)||!Array.isArray(value.members)||value.members.length>128||!Array.isArray(value.tasks)||value.tasks.length>1024)teamError();
  const version=x=>validRevision(x)&&x>0&&x<=rev;
  const ids=new Set(),members=new Map(),tasks=new Map();
  function identity(x){if(!record(x)||!validId(x.id)||ids.has(x.id))teamError();ids.add(x.id)}
  for(const m of value.members){
    identity(m);if(!["human","agent-seat"].includes(m.kind)||teamLabel(m.name,80)!==m.name||teamLabel(m.roleLabel,80)!==m.roleLabel||!version(m.configRevision))teamError();
    members.set(m.id,{id:m.id,kind:m.kind,name:m.name,roleLabel:m.roleLabel,configRevision:m.configRevision});
  }
  function dependencyIds(xs){if(!Array.isArray(xs)||xs.length>64||xs.some(x=>!validId(x))||new Set(xs).size!==xs.length)teamError();return [...xs]}
  for(const t of value.tasks){
    identity(t);if(!["human-manual","planned-execution"].includes(t.kind)||teamLabel(t.title,160)!==t.title||!version(t.assignmentRevision)||!version(t.dependencyRevision)||!version(t.modifiedRevision)||t.assignmentRevision>t.modifiedRevision||t.dependencyRevision>t.modifiedRevision||
      (t.manualCompletedRevision!==null&&(!version(t.manualCompletedRevision)||t.manualCompletedRevision!==t.modifiedRevision||t.kind!=="human-manual")))teamError();
    teamDescription(t.description);
    if(t.assignee!==null&&(!members.has(t.assignee)||members.get(t.assignee).kind!==(t.kind==="human-manual"?"human":"agent-seat")))teamError();
    const dependencies=dependencyIds(t.dependencies),blockedBy=dependencyIds(t.blockedBy);
    tasks.set(t.id,{id:t.id,kind:t.kind,title:t.title,description:t.description,assignee:t.assignee,assignmentRevision:t.assignmentRevision,dependencies,dependencyRevision:t.dependencyRevision,modifiedRevision:t.modifiedRevision,manualCompletedRevision:t.manualCompletedRevision,status:t.status,blockedBy,...manualLifecycleProjection(t,manualEnabled,rev)});
  }
  for(const t of tasks.values()){
    if(t.dependencies.some(id=>id===t.id||!tasks.has(id)))teamError();
    const blocked=t.dependencies.filter(id=>tasks.get(id).manualCompletedRevision===null);
    const status=manualLifecycleStatus(t,blocked);
    if(t.status!==status||JSON.stringify(t.blockedBy)!==JSON.stringify(blocked)||(t.manualCompletedRevision!==null&&(t.assignee===null||blocked.length)))teamError();
  }
  // Bounded iterative graph validation, no recursive renderer stack growth.
  const degrees=new Map(),dependents=new Map(),ready=[];
  for(const t of tasks.values()){degrees.set(t.id,t.dependencies.length);if(!t.dependencies.length)ready.push(t.id);for(const d of t.dependencies){if(!dependents.has(d))dependents.set(d,[]);dependents.get(d).push(t.id)}}
  for(let i=0;i<ready.length;i++)for(const d of dependents.get(ready[i])??[]){degrees.set(d,degrees.get(d)-1);if(degrees.get(d)===0)ready.push(d)}
  if(ready.length!==tasks.size)teamError();
  return {workspaceId:scope.workspaceId,workspaceEpoch:scope.workspaceEpoch,revision:rev,members:[...members.values()],tasks:[...tasks.values()]};
}
// Lookup only; host validation above still rejects duplicate and malformed IDs.
// Preserve Array.find's first-match behavior even if a direct caller supplies
// duplicate rows. Maps are derived afresh from the current catalog, not authority.
export function teamCatalogIndex(catalog){
  function firstById(rows){
    const result=new Map();
    for(const row of rows){
      const id=row.id;
      if(!result.has(id))result.set(id,row);
    }
    return result;
  }
  return {members:firstById(catalog.members),tasks:firstById(catalog.tasks)};
}
export function teamEditPayload(edit,catalog,manualEnabled=false){
  const {type}=edit,{members,tasks}=teamCatalogIndex(catalog);
  const member=members.get(edit.memberId),task=tasks.get(edit.taskId),taskId=task?.id;
  const deps=()=>{if(!Array.isArray(edit.dependencies)||edit.dependencies.length>64||new Set(edit.dependencies).size!==edit.dependencies.length||edit.dependencies.some(d=>d===taskId||!tasks.has(d)))teamError();return [...edit.dependencies].sort((a,b)=>BigInt(a)<BigInt(b)?-1:BigInt(a)>BigInt(b)?1:0)};
  if(type==="create-member"&&["human","agent-seat"].includes(edit.kind))return {type,kind:edit.kind,name:teamLabel(edit.name,80),roleLabel:teamLabel(edit.roleLabel,80)};
  if(type==="edit-member"&&member)return {type,memberId:member.id,expectedConfigRevision:member.configRevision,name:teamLabel(edit.name,80),roleLabel:teamLabel(edit.roleLabel,80)};
  if(type==="create-task"&&["human-manual","planned-execution"].includes(edit.kind))return {type,kind:edit.kind,title:teamLabel(edit.title,160),description:teamDescription(edit.description),dependencies:deps()};
  if(["start-human-task","cancel-human-task"].includes(type))return manualTransitionPayload(edit,task,manualEnabled);
  if(!task||!manualTaskMutable(task))teamError();
  if(type==="edit-task")return {type,taskId:task.id,expectedTaskRevision:task.modifiedRevision,title:teamLabel(edit.title,160),description:teamDescription(edit.description)};
  if(type==="assign"&&(edit.memberId===null||member?.kind===(task.kind==="human-manual"?"human":"agent-seat")))return {type,taskId:task.id,expectedAssignmentRevision:task.assignmentRevision,memberId:edit.memberId};
  if(type==="set-dependencies"){
    const dependencies=deps(),seen=new Set(),pending=[...dependencies];
    while(pending.length){const id=pending.pop();if(id===taskId)teamError();if(seen.has(id))continue;seen.add(id);const dependency=tasks.get(id);if(!dependency)teamError();pending.push(...dependency.dependencies)}
    return {type,taskId:task.id,expectedDependencyRevision:task.dependencyRevision,dependencies};
  }
  teamError();
}
export function validateTeamReceipt(receipt,scope,previous,edit,manualEnabled=false){
  if(!record(receipt)||!validId(receipt.requestId)||!["committed","no-change"].includes(receipt.disposition))teamError();
  const rev=scope.expectedRevision+(receipt.disposition==="committed"?1:0),next=validateTeamCatalog(receipt.snapshot,scope,rev,manualEnabled);
  if(receipt.disposition==="no-change"&&JSON.stringify(previous)!==JSON.stringify(next))teamError();
  const member=next.members.find(m=>m.id===edit.memberId),task=next.tasks.find(t=>t.id===edit.taskId);
  const equal=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
  const matched={
    "create-member":()=>receipt.disposition==="committed"&&next.members.length===previous.members.length+1&&next.members.some(m=>m.id===String(rev)&&m.kind===edit.kind&&m.name===edit.name&&m.roleLabel===edit.roleLabel&&m.configRevision===rev),
    "edit-member":()=>member?.name===edit.name&&member.roleLabel===edit.roleLabel,
    "create-task":()=>receipt.disposition==="committed"&&next.tasks.length===previous.tasks.length+1&&next.tasks.some(t=>t.id===String(rev)&&t.kind===edit.kind&&t.title===edit.title&&t.description===edit.description&&equal(t.dependencies,edit.dependencies)),
    "edit-task":()=>task?.title===edit.title&&task.description===edit.description,
    "assign":()=>task?.assignee===edit.memberId,
    "set-dependencies":()=>!!task&&equal(task.dependencies,edit.dependencies),
    "start-human-task":()=>manualTransitionReceiptMatches(previous,next,edit,receipt.disposition,manualEnabled),
    "cancel-human-task":()=>manualTransitionReceiptMatches(previous,next,edit,receipt.disposition,manualEnabled)
  }[edit.type];
  if(!matched?.())teamError();
  return {requestId:receipt.requestId,disposition:receipt.disposition,snapshot:next};
}
const modelError=()=>{throw Error("invalid native model response")};
const exact=(value,keys)=>record(value)&&Object.keys(value).length===keys.length&&keys.every(k=>Object.hasOwn(value,k));
const positiveRevision=x=>validRevision(x)&&x>0;
export function validateTeamSetup(value,s){
  if(s?.capabilities?.teamSetup!==true||
    !exact(value,["revision","bodyStorage","teamStorage","teamEnabled","runtimeEnabled"])||
    value.revision!==s.revision||
    !["bodyStorage","teamStorage","teamEnabled","runtimeEnabled"].every(k=>typeof value[k]==="boolean")||
    (value.teamStorage&&!value.bodyStorage)||(value.teamEnabled&&!value.teamStorage)||
    (value.runtimeEnabled&&!value.bodyStorage)||value.runtimeEnabled!==s.capabilities.runtime||
    value.teamEnabled!==(s.capabilities.teamCatalog===true&&s.capabilities.teamManualLifecycle===true))teamError();
  return {...value};
}
function teamEnableReceipt(value,known){
  if(!exact(value,["status","revision","bodyStorage","teamStorage","teamEnabled"])||
    !["denied","enabled"].includes(value.status)||value.revision!==known.revision||
    !["bodyStorage","teamStorage","teamEnabled"].every(k=>typeof value[k]==="boolean")||
    (value.status==="enabled"&&(!value.bodyStorage||!value.teamStorage||!value.teamEnabled))||
    (value.status==="denied"&&(value.bodyStorage!==known.bodyStorage||value.teamStorage!==known.teamStorage||value.teamEnabled!==false)))teamError();
  return {...value};
}
/** Execution setup is configuration only; it never grants team execution. */
export function validateTeamExecutionSetup(value,s){
  if(s?.capabilities?.teamExecutionSetup!==true||
    !exact(value,["revision","teamEnabled","executionStorage","executionSetupEnabled","runtimeEnabled","teamExecution"])||
    value.revision!==s.revision||!["teamEnabled","executionStorage","executionSetupEnabled","runtimeEnabled"].every(k=>typeof value[k]==="boolean")||
    value.teamExecution!==false||value.teamEnabled!==(s.capabilities.teamCatalog===true&&s.capabilities.teamManualLifecycle===true)||
    value.runtimeEnabled!==s.capabilities.runtime||(value.executionSetupEnabled&&(!value.teamEnabled||!value.executionStorage)))teamError();
  return {...value};
}
function executionSetupReceipt(value,known){
  if(exact(value,["status","revision","executionStorage"])&&value.status==="denied"&&value.revision===known.revision&&value.executionStorage===known.executionStorage)return {...value};
  if(!exact(value,["status","revision","executionStorage","executionSetupEnabled","teamExecution"])||value.status!=="enabled"||
    value.revision!==known.revision||value.executionStorage!==true||value.executionSetupEnabled!==true||value.teamExecution!==false)teamError();
  return {...value};
}
function memberBinding(row,scope,rev){
  if(!exact(row,["workspaceId","workspaceEpoch","memberId","memberRevision","bindingRevision","providerCatalogRevision","profileId","profileRevision","model","requiresRevalidation"])||
    row.workspaceId!==scope.workspaceId||row.workspaceEpoch!==scope.workspaceEpoch||!validId(row.memberId)||!positiveRevision(row.memberRevision)||
    !positiveRevision(row.bindingRevision)||row.memberRevision>=row.bindingRevision||row.bindingRevision>rev||
    !positiveRevision(row.providerCatalogRevision)||!validId(row.profileId)||!positiveRevision(row.profileRevision)||!modelName(row.model)||row.requiresRevalidation!==true)teamError();
  return {...row};
}
export function validateTeamMemberProfiles(value,scope,rev=scope?.expectedRevision){
  if(!scope||!exact(value,["workspaceId","workspaceEpoch","revision","bindings","teamExecution"])||!teamScopeMatch(value,scope,rev)||
    value.teamExecution!==false||!Array.isArray(value.bindings)||value.bindings.length>128)teamError();
  const ids=new Set(),bindings=value.bindings.map(row=>{const b=memberBinding(row,scope,rev);
    if(ids.has(b.memberId))teamError();ids.add(b.memberId);return b});
  return {workspaceId:scope.workspaceId,workspaceEpoch:scope.workspaceEpoch,revision:rev,bindings,teamExecution:false};
}
function sameBinding(a,b){return !!a&&!!b&&Object.keys(a).length===Object.keys(b).length&&Object.keys(a).every(k=>a[k]===b[k])}
export function teamMemberBindingReadback(before,after,receipt){
  if(!before||!after||before.workspaceId!==after.workspaceId||before.workspaceEpoch!==after.workspaceEpoch||after.teamExecution!==false)return false;
  const expected=new Map(before.bindings.map(row=>[row.memberId,row]));
  if(receipt.status==="bound")expected.set(receipt.binding.memberId,receipt.binding);
  else if(receipt.status!=="denied")return false;
  return after.revision===receipt.revision&&after.bindings.length===expected.size&&after.bindings.every(row=>sameBinding(row,expected.get(row.memberId)));
}
// Read-only retained task scope also exists before catalog activation after restart.
export function teamActionScope(s){
  if(s?.capabilities?.teamExecutionActions!==true||projectInitialMode(s))return null;
  const w=s.workspaces.find(x=>x.id===s.selectedWorkspaceId);
  return w?{workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,expectedRevision:s.revision}:null;
}
export function teamWaveScope(s){
  return s?.capabilities?.teamExecutionWave===true&&s.capabilities.teamExecutionActions===true&&s.capabilities.teamExecutionSetup===true?teamActionScope(s):null;
}
function waveIds(ids){
  if(!Array.isArray(ids)||ids.length<1||ids.length>6||ids.some(id=>!validId(id))||new Set(ids).size!==ids.length)teamError();
  return [...ids];
}
export function validateTeamExecution(value,s,taskId){
  s=validateSnapshot(s);const scope=teamActionScope(s);
  if(!scope||!validId(taskId))teamError();
  if(value===null)return null;
  if(!exact(value,["workspaceId","workspaceEpoch","revision","taskId","runId","phase","cancelRequested","profileId","profileRevision","model","termination","result"])||
    !teamScopeMatch(value,scope)||value.taskId!==taskId||!validId(value.runId)||!validId(value.profileId)||!positiveRevision(value.profileRevision)||
    !modelName(value.model)||!["queued","dispatch-uncertain","closed"].includes(value.phase)||typeof value.cancelRequested!=="boolean")teamError();
  const run=s.runs.find(r=>r.id===value.runId);
  if(!run||run.workspaceId!==scope.workspaceId||run.workspaceEpoch!==scope.workspaceEpoch||run.phase!==value.phase||run.cancelRequested!==value.cancelRequested)teamError();
  const result=value.result;
  if(result!==null){
    if(!exact(result,["id","body","review"])||!validId(result.id)||typeof result.body!=="string"||!result.body.length||
      transcriptTextBytes(result.body)>262144||result.body.includes("\0")||!["unreviewed","accepted","rejected"].includes(result.review)||
      value.phase!=="closed"||value.termination!==null||run.resultState!==result.review)teamError();
  }else if(run.resultState!=="none"||(value.phase==="closed"?!["not-attempted","remote-outcome-unknown","cancelled-before-dispatch"].includes(value.termination):value.termination!==null))teamError();
  return {...value,result:result===null?null:{...result}};
}
/** Continuity of already validated observations of one retained native run.
 * The initial result is trusted native readback. Once observed, immutable
 * terminal identity/body/reason cannot silently change on later reads. */
export function teamRunContinuity(prior,next){
  if(prior===null)return true;
  if(!prior||!next||next.revision<prior.revision||
    ["workspaceId","workspaceEpoch","taskId","runId","profileId","profileRevision","model"].some(key=>prior[key]!==next[key]))return false;
  const phaseOrder=["queued","dispatch-uncertain","closed"];
  if(!phaseOrder.includes(prior.phase)||!phaseOrder.includes(next.phase)||phaseOrder.indexOf(next.phase)<phaseOrder.indexOf(prior.phase)||
    prior.cancelRequested&&!next.cancelRequested)return false;
  const sameResult=(a,b)=>a===null?b===null:!!b&&a.id===b.id&&a.body===b.body&&a.review===b.review;
  if(next.revision===prior.revision)return next.phase===prior.phase&&next.cancelRequested===prior.cancelRequested&&
    next.termination===prior.termination&&sameResult(prior.result,next.result);
  if(prior.phase!=="closed")return true;
  if(next.phase!=="closed"||next.cancelRequested!==prior.cancelRequested||next.termination!==prior.termination)return false;
  if(prior.result===null)return next.result===null;
  return !!next.result&&next.result.id===prior.result.id&&next.result.body===prior.result.body&&
    (prior.result.review===next.result.review||prior.result.review==="unreviewed"&&["accepted","rejected"].includes(next.result.review));
}
export function validatePriorTeamCandidates(value,s){
  const scope=teamActionScope(s);
  if(!scope||s.capabilities.runtime||!exact(value,["workspaceId","workspaceEpoch","revision","candidates"])||
    !teamScopeMatch(value,scope)||!Array.isArray(value.candidates)||value.candidates.length>1024)teamError();
  const ids=new Set(),runs=new Set(),candidates=value.candidates.map(row=>{
    const r=validateTeamExecution(row,s,row?.taskId);
    if(!r||r.phase==="closed"||ids.has(r.taskId)||runs.has(r.runId))teamError();
    ids.add(r.taskId);runs.add(r.runId);return r;
  });
  return {...value,candidates};
}
function taskReceipt(value,s,status,keys,increment){
  if(!exact(value,["status","revision",...keys])||value.status!==status||
    !validRevision(value.revision)||value.revision!==s.revision+increment)teamError();
  return {...value};
}
function taskDenied(value,s){return exact(value,["status","revision"])&&value.status==="denied"&&value.revision===s.revision}
// Project grants are volatile native authority, scoped to the selected
// workspace and epoch. No raw root path or network operation is accepted;
// only explicitly requested validated relative names and bounded text return.
const projectError=()=>{throw Error("invalid native project state")};
export function projectAccessMode(s){
  const caps=s?.capabilities;
  if(!caps||["projectReadOnly","projectMetadata","projectOwnedArea"].some(flag=>Object.hasOwn(caps,flag)&&typeof caps[flag]!=="boolean"))return null;
  const full=caps.projectReadOnly===true,metadata=caps.projectMetadata===true,owned=caps.projectOwnedArea===true;
  // The owned Windows area is a strictly narrower read-only companion, not
  // an independent authority or a metadata capability. No implied grant.
  if(full===metadata||owned&&!full)return null;
  return metadata?"metadata":owned?"owned-area":"text";
}
export function projectScope(s){
  if(!projectAccessMode(s))return null;
  const w=s.workspaces.find(x=>x.id===s.selectedWorkspaceId);
  return w?{workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,expectedRevision:s.revision}:null;
}
// Distinct explicitly opened ProjectInitial storage / native worker path.
export function projectTaskScope(s){
  if(!projectInitialMode(s)||s?.capabilities?.projectTaskExecution!==true||projectAccessMode(s)!=="text")return null;
  return projectScope(s);
}
const c5Error=()=>{throw Error("invalid native project task")};
export function validateProjectTaskSetup(value,s){
  const scope=projectTaskScope(s);
  if(!scope||!exact(value,["revision","projectExecution","grantReady"])||value.revision!==scope.expectedRevision||
    typeof value.projectExecution!=="boolean"||typeof value.grantReady!=="boolean"||
    value.grantReady&&!value.projectExecution||
    value.projectExecution&&(s.capabilities.runtime!==true||s.capabilities.teamCatalog!==true||projectTaskMutationBlocked(s)||projectRunBlocked(s)))c5Error();
  return {...value};
}
const projectStages=["queued-recorded","initial-armed-unsettled","tool-request-recorded","local-read-admitted","local-result-recorded","disclosure-armed","completed","closed-unknown"];
export function validateProjectTaskStatus(value,s,runId){
  const scope=projectTaskScope(s);
  if(!scope||!validId(runId)||
    !exact(value,["workspaceId","workspaceEpoch","runId","revision","stage","cancelObserved","revocationObserved","resultId","review","reviewId"])||
    !teamScopeMatch(value,scope)||value.runId!==runId||!projectStages.includes(value.stage)||
    typeof value.cancelObserved!=="boolean"||typeof value.revocationObserved!=="boolean"||
    !["unreviewed","accepted","rejected"].includes(value.review)||(value.review==="unreviewed"?value.reviewId!==null:!validId(value.reviewId))||
    (value.stage==="completed"?!validId(value.resultId):value.resultId!==null||value.review!=="unreviewed"))c5Error();
  const run=s.runs.find(row=>row.id===runId);
  if(!run||run.workspaceId!==scope.workspaceId||run.workspaceEpoch!==scope.workspaceEpoch||
    (value.stage==="queued-recorded"?run.phase!=="queued":
      ["completed","closed-unknown"].includes(value.stage)?run.phase!=="closed":!["dispatch-uncertain","stopping"].includes(run.phase))||
    (value.stage==="completed"?run.resultState!==value.review:run.resultState!=="none"))c5Error();
  return {...value};
}
export function validateProjectTaskLink(value,s,taskId){
  const scope=projectTaskScope(s);
  if(!scope||!validId(taskId)||!exact(value,["workspaceId","workspaceEpoch","taskId","revision","run"])||
    !teamScopeMatch(value,scope)||value.taskId!==taskId)c5Error();
  return {...value,run:value.run===null?null:validateProjectTaskStatus(value.run,s,value.run?.runId)};
}
export function validateProjectTaskResult(value,s,status){
  const known=validateProjectTaskStatus(status,s,status?.runId),scope=projectTaskScope(s);
  if(known.stage!=="completed"||
    !exact(value,["workspaceId","workspaceEpoch","runId","revision","resultId","text"])||!teamScopeMatch(value,scope)||
    value.runId!==known.runId||value.resultId!==known.resultId)c5Error();
  try{transcriptText(value.text,true,"assistant")}catch{c5Error()}
  return {...value};
}
function projectTaskReceipt(value,s,taskId){
  const scope=projectTaskScope(s);
  if(!scope||!validId(taskId)||!record(value)||value.taskId!==taskId||!validRevision(value.revision)||
    value.workspaceId!==scope.workspaceId||value.workspaceEpoch!==scope.workspaceEpoch)c5Error();
  const common=["status","workspaceId","workspaceEpoch","taskId","revision"];
  if(["denied-before-admission","cancelled-before-admission"].includes(value.status)){
    if(!exact(value,common)||value.revision!==s.revision)c5Error();
  }else if(["closed-unknown","completed"].includes(value.status)){
    if(!exact(value,[...common,"runId",...(value.status==="completed"?["resultId"]:[])])||
      value.revision<=s.revision||!validId(value.runId)||s.runs.some(run=>run.id===value.runId)||
      value.status==="completed"&&!validId(value.resultId))c5Error();
  }else c5Error();
  return {...value};
}
// Native LSP is an explicitly reviewed, local process owner (not a
// renderer-addressable shell or a sandbox). No commands, paths, documents,
// approval booleans or model requests are sent through this adapter.
const lspError=()=>{throw Error("invalid native language-service state")};
export function nativeLspScope(s){
  if(s?.capabilities?.nativeLsp!==true)return null;
  const w=s.workspaces.find(row=>row.id===s.selectedWorkspaceId);
  return w?{workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,expectedRevision:s.revision}:null;
}
const lspPhases=["idle","unknown","selecting","active","document_review","document_ready","querying","stopping"];
function lspText(value,max){
  return typeof value==="string"&&transcriptTextBytes(value)<=max&&
    !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value);
}
function lspRelative(value){
  return lspText(value,1024)&&value.length>0&&!/[\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(value)&&
    value.split("/").every(part=>part.length>0&&part!=="."&&part!=="..");
}
export function validateNativeLspStatus(value,s){
  if(s?.capabilities?.nativeLsp!==true||
    !exact(value,["phase","sessionId","workspaceId","workspaceEpoch","revision","document","hoverSupported"])||
    !lspPhases.includes(value.phase)||typeof value.hoverSupported!=="boolean")lspError();
  if(["idle","unknown"].includes(value.phase)){
    if(value.sessionId!==null||value.workspaceId!==null||value.workspaceEpoch!==null||value.revision!==null||value.document!==null||value.hoverSupported)lspError();
  }else{
    const scope=nativeLspScope(s);
    if(!scope||!teamScopeMatch(value,scope)||!validId(value.sessionId)||
      value.document!==null&&!lspRelative(value.document)||
      ["selecting","active","document_review"].includes(value.phase)&&value.document!==null||
      ["selecting","document_review","querying","stopping"].includes(value.phase)&&value.hoverSupported)lspError();
  }
  return {...value};
}
function lspSessionPayload(s,known,phase){
  known=validateNativeLspStatus(known,s);const scope=nativeLspScope(s);
  if(!scope||!validId(known.sessionId)||(phase&&known.phase!==phase))lspError();
  return {sessionId:known.sessionId,...scope};
}
const lspPosition=x=>Number.isInteger(x)&&x>=0&&x<=2147483647;
const projectStem=new Set(["con","prn","aux","nul","conin$","conout$","credentials","credential","secrets","secret","passwords","password","id_rsa","id_dsa","id_ed25519","id_ecdsa","auth","token","tokens","apikey","api-key","api_key","api_keys","api-keys","private_key","private-key","service-account","service_account"]);
const projectExt=new Set(["pem","key","p12","pfx","kdbx","ppk"]);
function projectName(name){
  if(typeof name!=="string"||!name.length||transcriptTextBytes(name)>255||name.startsWith(".")||/[. ]$/.test(name)||
    name.replace(/^\p{White_Space}+|\p{White_Space}+$/gu,"")!==name||/[\p{Cc}\/\\:*?<>|"\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u.test(name)||
    /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(name))projectError();
  const lower=name.replace(/[A-Z]/g,c=>c.toLowerCase()),parts=lower.split("."),stem=parts[0].replace(/[. ]+$/,"");
  if(projectStem.has(stem)||/^(?:com|lpt)[1-9¹²³]$/.test(stem)||(parts.length>1&&projectExt.has(parts.at(-1))))projectError();
  return name;
}
export function projectComponents(value,allowEmpty=true){
  if(!Array.isArray(value)||value.length>16||(!allowEmpty&&!value.length))projectError();
  const parts=value.map(projectName);
  if(transcriptTextBytes(parts.join("/"))>2048)projectError();
  return parts;
}
function projectScopeMatches(value,scope){
  return !!scope&&record(value)&&validId(value.grantId)&&value.workspaceId===scope.workspaceId&&value.workspaceEpoch===scope.workspaceEpoch&&value.revision===scope.expectedRevision;
}
export function validateProjectGrant(value,s){
  const scope=projectScope(s);if(!scope)projectError();
  if(value===null)return null;
  if(!exact(value,["grantId","workspaceId","workspaceEpoch","revision","displayName"])||!projectScopeMatches(value,scope))projectError();
  projectName(value.displayName);
  return {...value};
}
function projectPayload(s,grant,components,allowEmpty=true){
  s=validateSnapshot(s);const scope=projectScope(s);
  const known=validateProjectGrant(grant,s);if(!known)projectError();
  return {...scope,grantId:known.grantId,...(components===undefined?{}:{components:projectComponents(components,allowEmpty)})};
}
function validateProjectListing(value,s,grant){
  const scope=projectScope(s),known=validateProjectGrant(grant,s);
  if(!known||!exact(value,["grantId","workspaceId","workspaceEpoch","revision","entries","excluded"])||!projectScopeMatches(value,scope)||
    value.grantId!==known.grantId||!Array.isArray(value.entries)||value.entries.length>256||!validRevision(value.excluded)||value.entries.length+value.excluded>4096)projectError();
  const names=new Set(),entries=value.entries.map(entry=>{
    if(!exact(entry,["name","kind","bytes"])||!["directory","file"].includes(entry.kind)||
      (entry.kind==="directory"?entry.bytes!==null:!validRevision(entry.bytes)))projectError();
    projectName(entry.name);if(names.has(entry.name))projectError();names.add(entry.name);return {...entry};
  });
  return {...value,entries};
}
function validateProjectText(value,s,grant){
  const scope=projectScope(s),known=validateProjectGrant(grant,s);
  if(!known||!exact(value,["grantId","workspaceId","workspaceEpoch","revision","bytes","text"])||!projectScopeMatches(value,scope)||
    value.grantId!==known.grantId||!validRevision(value.bytes)||value.bytes>1048576||typeof value.text!=="string"||value.text.includes("\0")||
    /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value.text)||transcriptTextBytes(value.text)!==value.bytes)projectError();
  return {...value};
}
const modelName=x=>typeof x==="string"&&/^[A-Za-z0-9._:/-]{1,128}$/.test(x);
const profileMode=x=>["anonymous","bearer-required"].includes(x);
export function validateProviderProfiles(value,requireSessionUncertain,requireTransport,requireReactivation=false){
  const hasSession=record(value)&&Object.hasOwn(value,"sessionUncertain");
  if((requireSessionUncertain!==undefined&&hasSession!==requireSessionUncertain)||
    (hasSession&&typeof value.sessionUncertain!=="boolean")||
    !exact(value,["runtimeEnabled","transcriptBody","catalogRevision","profiles","activeProfileId","activeProfileRevision",...(hasSession?["sessionUncertain"]:[])])||
    typeof value.runtimeEnabled!=="boolean"||typeof value.transcriptBody!=="boolean"||!Array.isArray(value.profiles)||value.profiles.length>1024)modelError();
  if(!value.runtimeEnabled){
    if(value.catalogRevision!==null||value.profiles.length||value.activeProfileId!==null||value.activeProfileRevision!==null)modelError();
  }else if(!validRevision(value.catalogRevision)||!value.transcriptBody)modelError();
  const ids=new Set();
  const hasTransport=requireTransport??value.profiles.some(p=>record(p)&&Object.hasOwn(p,"transport"));
  const profiles=value.profiles.map(p=>{
    if(!exact(p,["id","revision","model","mode","state","credentialStatus",...(hasTransport?["transport"]:[]),...(requireReactivation?["projectReactivationEligible"]:[])])||!validId(p.id)||ids.has(p.id)||!positiveRevision(p.revision)||!modelName(p.model)||!profileMode(p.mode)||
      !["enabled","disabled","removed"].includes(p.state)||!["anonymous","missing","ready"].includes(p.credentialStatus)||
      (requireReactivation&&(typeof p.projectReactivationEligible!=="boolean"||p.projectReactivationEligible&&(p.state!=="enabled"||p.transport==="unavailable")))||
      (hasTransport&&(!["public-https","local-loopback-anonymous","unavailable"].includes(p.transport)||
        (p.transport==="local-loopback-anonymous"&&p.mode!=="anonymous")||
        (p.state==="removed"&&p.transport!=="unavailable"))))modelError();
    ids.add(p.id);return {...p};
  });
  if(value.activeProfileId===null){if(value.activeProfileRevision!==null)modelError()}
  else if(!validId(value.activeProfileId)||!positiveRevision(value.activeProfileRevision)||
    !profiles.some(p=>p.id===value.activeProfileId&&p.revision===value.activeProfileRevision&&p.state==="enabled"))modelError();
  for(const p of profiles){
    const active=p.id===value.activeProfileId&&p.revision===value.activeProfileRevision;
    const expected=active?(p.mode==="anonymous"?"anonymous":"ready"):"missing";
    if(p.credentialStatus!==expected||(active&&p.transport==="unavailable"))modelError();
  }
  return {runtimeEnabled:value.runtimeEnabled,transcriptBody:value.transcriptBody,catalogRevision:value.catalogRevision,profiles,
    activeProfileId:value.activeProfileId,activeProfileRevision:value.activeProfileRevision,...(hasSession?{sessionUncertain:value.sessionUncertain}:{})};
}
export function activeModelProfile(value){
  return value?.runtimeEnabled===true&&value.sessionUncertain!==true?value.profiles.find(p=>p.id===value.activeProfileId&&p.revision===value.activeProfileRevision&&p.state==="enabled"&&p.transport!=="unavailable"&&
    (p.mode==="anonymous"?p.credentialStatus==="anonymous":p.credentialStatus==="ready"))??null:null;
}
// The form and IPC boundary use the same syntax checks. Return only field
// identifiers, never user input. Destination admission stays with the host.
export function providerCredentialIssue(mode,value){
  if(!profileMode(mode))return "mode";
  if(mode==="anonymous")return value===null?null:"credential";
  return typeof value==="string"&&/^[!-~]{1,8192}$/.test(value)?null:"credential";
}
export function providerInputIssue(endpoint,model,mode,credential,transport="public-https"){
  if(typeof endpoint!=="string"||endpoint.length>4096)return "endpoint";
  let parsed;try{parsed=new URL(endpoint)}catch{return "endpoint"}
  if(!["public-https","local-loopback-anonymous"].includes(transport))return "transport";
  if(parsed.username||parsed.password||parsed.port==="0"||endpoint.includes("?")||endpoint.includes("#")||endpoint.includes("\\")||parsed.pathname==="/"||endpoint!==parsed.href)return "endpoint";
  if(transport==="public-https"){
    if(parsed.protocol!=="https:")return "endpoint";
  }else{
    if(parsed.protocol!=="http:"||!["127.0.0.1","[::1]"].includes(parsed.hostname)||!parsed.port||Number(parsed.port)<1||Number(parsed.port)>65535)return "endpoint";
    if(mode!=="anonymous")return "mode";
  }
  if(!modelName(model))return "model";
  return providerCredentialIssue(mode,credential);
}
function enableReceipt(value,s){
  if(!exact(value,["status","revision","transcriptBody"])||!["enabled","denied"].includes(value.status)||!validRevision(value.revision)||value.revision<s.revision||typeof value.transcriptBody!=="boolean"||
     (value.status==="enabled"&&!value.transcriptBody)||(value.status==="denied"&&value.revision!==s.revision))modelError();
  return {...value};
}
function activationReceipt(value,known,profile=null){
  if(exact(value,["status"])&&value.status==="denied")return {status:"denied"};
  if(!exact(value,["status","catalogRevision","profileId","profileRevision"])||value.status!=="activated"||!validRevision(value.catalogRevision)||value.catalogRevision!==known.catalogRevision+(profile?1:3)||
    !validId(value.profileId)||!positiveRevision(value.profileRevision)||(profile?(profile.id!==value.profileId||profile.revision+1!==value.profileRevision):
      (value.profileRevision!==3||known.profiles.some(p=>p.id===value.profileId))))modelError();
  return {...value};
}
function modelScope(s,requiresRuntime=true){
  s=validateSnapshot(s);const scope=transcriptScope(s);
  if(!scope||(requiresRuntime&&!s.capabilities.runtime)||s.capabilities.modelSetup!==true)modelError();
  return {workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision};
}
function recoveryScope(s){
  s=validateSnapshot(s);
  if(s.capabilities.modelRecovery!==true||s.capabilities.runtime)modelError();
  return modelScope(s,false);
}
export function validatePriorModelRecovery(value,s){
  const scope=recoveryScope(s);
  if(!exact(value,["workspaceId","workspaceEpoch","revision","candidates"])||value.workspaceId!==scope.workspaceId||value.workspaceEpoch!==scope.workspaceEpoch||value.revision!==scope.expectedRevision||!Array.isArray(value.candidates)||value.candidates.length>10000)modelError();
  const runs=new Map(s.runs.map(r=>[r.id,r])),ids=new Set(),users=new Set();
  const candidates=value.candidates.map(c=>{
    if(!exact(c,["runId","userMessageId","profileId","profileRevision","cancelRequested"])||!validId(c.runId)||!validId(c.userMessageId)||!validId(c.profileId)||!positiveRevision(c.profileRevision)||typeof c.cancelRequested!=="boolean"||ids.has(c.runId)||users.has(c.userMessageId))modelError();
    const run=runs.get(c.runId);
    if(!run||run.workspaceId!==scope.workspaceId||run.workspaceEpoch!==scope.workspaceEpoch||run.phase!=="dispatch-uncertain"||run.resultState!=="none"||run.cancelRequested!==c.cancelRequested)modelError();
    ids.add(c.runId);users.add(c.userMessageId);return {...c};
  });
  return {workspaceId:scope.workspaceId,workspaceEpoch:scope.workspaceEpoch,revision:scope.expectedRevision,candidates};
}
function recoveryReceipt(value,scope,candidate){
  if(exact(value,["status","revision"])&&value.status==="denied"&&value.revision===scope.expectedRevision)return {...value};
  if(!exact(value,["status","revision","workspaceId","workspaceEpoch","runId","userMessageId","termination"])||value.status!=="closed"||!validRevision(value.revision)||value.revision!==scope.expectedRevision+1||value.workspaceId!==scope.workspaceId||value.workspaceEpoch!==scope.workspaceEpoch||value.runId!==candidate.runId||value.userMessageId!==candidate.userMessageId||value.termination!=="remote-outcome-unknown")modelError();
  return {...value};
}
export function validateModelStatus(value,s,userMessageId){
  const scope=modelScope(s,false);
  if(!validId(userMessageId))modelError();
  if(value===null)return null;
  const fields=["workspaceId","workspaceEpoch","userMessageId","runId","revision","phase","cancelRequested","termination","resultMessageId","profileId","profileRevision"];
  if(record(value)&&Object.hasOwn(value,"preview")){
    if(value.phase!=="dispatch-uncertain"||value.cancelRequested!==false||s.capabilities.runtime!==true)modelError();
    // Whitespace is valid provisional text; keep the same well-formed UTF-8
    // and byte bound as verified transcript replies, including old WebViews.
    if(typeof value.preview!=="string"||value.preview.length>262144||value.preview.includes("\0")||
      /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value.preview)||transcriptTextBytes(value.preview)>262144)modelError();
    fields.push("preview");
  }
  if(!exact(value,fields)||
    value.workspaceId!==scope.workspaceId||value.workspaceEpoch!==scope.workspaceEpoch||value.userMessageId!==userMessageId||!validId(value.runId)||value.revision!==scope.expectedRevision||
    !["dispatch-uncertain","closed"].includes(value.phase)||typeof value.cancelRequested!=="boolean"||![null,"not-attempted","remote-outcome-unknown"].includes(value.termination)||
    !(value.resultMessageId===null||validId(value.resultMessageId))||!validId(value.profileId)||!positiveRevision(value.profileRevision))modelError();
  if(value.phase==="dispatch-uncertain"?(value.termination!==null||value.resultMessageId!==null):
    ((value.termination===null)===(value.resultMessageId===null)||(value.resultMessageId!==null&&value.cancelRequested)))modelError();
  return {...value};
}
function admissionReceipt(value,s,userMessageId){
  if(exact(value,["status"])&&["denied","not-attempted"].includes(value.status))return {status:value.status};
  if(!exact(value,["status","runId","userMessageId","revision"])||value.status!=="admitted"||!validId(value.runId)||value.userMessageId!==userMessageId||value.revision!==s.revision+1)modelError();
  return {...value};
}

const purgePositions=["head","tail","both"];
export function validatePurgeSettings(value){
  if(!record(value)||Object.keys(value).length!==4||
    typeof value.enabled!=="boolean"||typeof value.presetText!=="string"||
    typeof value.presetPosition!=="string"||!purgePositions.includes(value.presetPosition)||
    !Array.isArray(value.rewriteRules)||value.rewriteRules.length>64)modelError();
  if(utf8.encode(value.presetText).length>65536||value.presetText.includes("\0"))modelError();
  const rewriteRules=value.rewriteRules.map(rule=>{
    if(!record(rule)||Object.keys(rule).length!==3||typeof rule.from!=="string"||
      typeof rule.to!=="string"||typeof rule.enabled!=="boolean"||
      rule.from.includes("\0")||rule.to.includes("\0")||
      utf8.encode(rule.from).length>2048||utf8.encode(rule.to).length>2048)modelError();
    return {from:rule.from.trim(),to:rule.to,enabled:rule.enabled};
  }).filter(rule=>rule.from.length>0);
  return {enabled:value.enabled,presetText:value.presetText,presetPosition:value.presetPosition,rewriteRules};
}

// Native signed-package management only. No renderer-held trust keys,
// file paths, approval tokens, package bytes, or executable plugin access.
const pluginError=()=>{throw Error("invalid native plugin management")};
const pluginHash=x=>typeof x==="string"&&/^[0-9a-f]{64}$/.test(x);
const pluginOpaque=x=>typeof x==="string"&&/^[0-9a-f]{32}$/.test(x)&&/[^0]/.test(x);
const pluginSource=x=>typeof x==="string"&&/^[a-z0-9_-]{1,64}$/.test(x);
const pluginId=x=>typeof x==="string"&&x.length<=64&&x.split(".").every(p=>/^[a-z](?:[a-z0-9-]*[a-z0-9])?$/.test(p));
const pluginVersion=x=>typeof x==="string"&&/^(0|[1-9][0-9]{0,9})(\.(0|[1-9][0-9]{0,9})){2}$/.test(x)&&x.split(".").every(p=>Number(p)<=4294967295);
const pluginCapabilities=["format_tool_output","propose_review_findings","redact_context"];
const pluginSorted=(rows,key)=>rows.every((row,i)=>i===0||key(rows[i-1])<key(row));
const pluginEqual=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
function pluginVersionCompare(a,b){
  const aa=a.split(".").map(Number),bb=b.split(".").map(Number);
  for(let i=0;i<3;i++)if(aa[i]!==bb[i])return aa[i]-bb[i];return 0;
}
function pluginStamp(value){
  if(!exact(value,["revision","stateSha256"])||!u64(value.revision)||!pluginHash(value.stateSha256))pluginError();
  return {revision:value.revision,stateSha256:value.stateSha256};
}
function pluginMetadata(value,offer=false){
  const keys=["plugin_id","kind","abi","version","source_id","signer_id","signer_key_sha256","state","pack_sha256","manifest_sha256","payload_sha256","pack_bytes","required_capabilities","optional_capabilities"];
  if(!exact(value,keys)||!pluginId(value.plugin_id)||!pluginVersion(value.version)||!pluginSource(value.source_id)||!pluginSource(value.signer_id)||
    ![value.signer_key_sha256,value.pack_sha256,value.manifest_sha256,value.payload_sha256].every(pluginHash)||
    (offer?value.state!==null:!["installed_inactive","disabled"].includes(value.state))||
    !((value.kind==="core_wasm"&&value.abi==="core1_v1")||(value.kind==="data_pack"&&value.abi==="data_v1"))||
    !Number.isSafeInteger(value.pack_bytes)||value.pack_bytes<=80||value.pack_bytes>80+65536+(value.kind==="core_wasm"?2:16)*1024*1024)pluginError();
  const caps=xs=>Array.isArray(xs)&&xs.length<=3&&xs.every(x=>pluginCapabilities.includes(x))&&pluginSorted(xs,x=>x);
  if(!caps(value.required_capabilities)||!caps(value.optional_capabilities)||value.required_capabilities.some(x=>value.optional_capabilities.includes(x))||
    (value.kind==="data_pack"?value.required_capabilities.length+value.optional_capabilities.length!==0:value.required_capabilities.length+value.optional_capabilities.length===0))pluginError();
  return Object.fromEntries(keys.map(k=>[k,Array.isArray(value[k])?[...value[k]]:value[k]]));
}
const pluginSameIdentity=(a,b)=>!!a&&!!b&&["plugin_id","kind","abi","source_id","signer_id","signer_key_sha256"].every(k=>a[k]===b[k]);
export function validatePluginInventory(value){
  if(!exact(value,["managementOnly","sessionId","status","stamp","installed","offers","rollbackCandidates","trustedSources"])||
    value.managementOnly!==true||!pluginOpaque(value.sessionId)||!["ready","needs_recovery"].includes(value.status)||
    !Array.isArray(value.trustedSources)||value.trustedSources.length<1||value.trustedSources.length>8||
    !Array.isArray(value.installed)||value.installed.length>128||!Array.isArray(value.offers)||value.offers.length>64||
    !Array.isArray(value.rollbackCandidates)||value.rollbackCandidates.length>128)pluginError();
  const trustedSources=value.trustedSources.map(row=>{
    if(!exact(row,["sourceId","signerId","signerKeySha256","pluginIds"])||!pluginSource(row.sourceId)||!pluginSource(row.signerId)||!pluginHash(row.signerKeySha256)||
      !Array.isArray(row.pluginIds)||row.pluginIds.length<1||row.pluginIds.length>32||row.pluginIds.some(id=>!pluginId(id))||!pluginSorted(row.pluginIds,x=>x))pluginError();
    return {sourceId:row.sourceId,signerId:row.signerId,signerKeySha256:row.signerKeySha256,pluginIds:[...row.pluginIds]};
  });
  if(!pluginSorted(trustedSources,x=>x.sourceId)||trustedSources.reduce((n,row)=>n+row.pluginIds.length,0)>32)pluginError();
  if(value.status==="needs_recovery"&&(value.stamp!==null||value.installed.length||value.offers.length||value.rollbackCandidates.length))pluginError();
  const stamp=value.status==="ready"?pluginStamp(value.stamp):null;
  const installed=value.installed.map(row=>pluginMetadata(row)),offers=value.offers.map(row=>pluginMetadata(row,true)),rollbackCandidates=value.rollbackCandidates.map(row=>pluginMetadata(row));
  for(const rows of [installed,offers,rollbackCandidates]){
    if(!pluginSorted(rows,row=>row.plugin_id)||rows.some(row=>!trustedSources.some(source=>source.sourceId===row.source_id&&source.signerId===row.signer_id&&source.signerKeySha256===row.signer_key_sha256&&source.pluginIds.includes(row.plugin_id))))pluginError();
  }
  for(const row of rollbackCandidates){
    const current=installed.find(item=>item.plugin_id===row.plugin_id);
    if(!pluginSameIdentity(current,row)||current.state!==row.state||pluginVersionCompare(row.version,current.version)>=0||row.pack_sha256===current.pack_sha256)pluginError();
  }
  return {managementOnly:true,sessionId:value.sessionId,status:value.status,stamp,installed,offers,rollbackCandidates,trustedSources};
}
export function pluginChangeSpec(known,action,id){
  known=validatePluginInventory(known);
  if(known.status!=="ready"||!pluginId(id))pluginError();
  const current=known.installed.find(row=>row.plugin_id===id)??null,
    offer=known.offers.find(row=>row.plugin_id===id)??null,rollback=known.rollbackCandidates.find(row=>row.plugin_id===id)??null;
  let expectedAfter=null,expectedRollback=null,next=null;
  if(action==="install"&&!current&&offer){expectedAfter={...offer,state:"installed_inactive"};next=offer.pack_sha256}
  else if(action==="update"&&pluginSameIdentity(current,offer)&&pluginVersionCompare(offer.version,current.version)>0&&offer.pack_sha256!==current.pack_sha256){
    expectedAfter={...offer,state:current.state};expectedRollback=current;next=offer.pack_sha256;
  }else if(action==="disable"&&current?.state==="installed_inactive"){
    expectedAfter={...current,state:"disabled"};expectedRollback=rollback?{...rollback,state:"disabled"}:null;
  }else if(action==="reopen_inactive"&&current?.state==="disabled"){
    expectedAfter={...current,state:"installed_inactive"};expectedRollback=rollback?{...rollback,state:"installed_inactive"}:null;
  }else if(action==="remove"&&current){/* native confirmation drops current and retained refs */}
  else if(action==="rollback"&&current&&rollback){expectedAfter=rollback;next=rollback.pack_sha256}
  else pluginError();
  return {action,pluginId:id,expectedPreviousPackSha256:current?.pack_sha256??null,proposedNextPackSha256:next,expectedAfter,expectedRollback};
}
function pluginActionReceipt(value,known,spec,requestId){
  if(!exact(value,["managementOnly","outcome","requestId","action","pluginId","beforeStamp","afterStamp","verifiedAfter"])||
    value.managementOnly!==true||!["applied","unknown"].includes(value.outcome)||value.requestId!==requestId||value.action!==spec.action||value.pluginId!==spec.pluginId||
    !pluginEqual(pluginStamp(value.beforeStamp),known.stamp))pluginError();
  const afterStamp=value.afterStamp===null?null:pluginStamp(value.afterStamp);
  if(value.outcome==="unknown"){if(value.verifiedAfter!==null)pluginError();return {...value,beforeStamp:known.stamp,afterStamp};}
  const verifiedAfter=value.verifiedAfter===null?null:pluginMetadata(value.verifiedAfter);
  if(!afterStamp||BigInt(afterStamp.revision)!==BigInt(known.stamp.revision)+1n||afterStamp.stateSha256===known.stamp.stateSha256||!pluginEqual(verifiedAfter,spec.expectedAfter))pluginError();
  return {...value,beforeStamp:known.stamp,afterStamp,verifiedAfter};
}
function pluginRowsAfter(rows,id,replacement){
  const next=rows.filter(row=>row.plugin_id!==id);
  if(replacement)next.push(replacement);
  return next.sort((a,b)=>a.plugin_id<b.plugin_id?-1:a.plugin_id>b.plugin_id?1:0);
}
export function pluginApplyReadback(before,after,spec,receipt){
  try{
    before=validatePluginInventory(before);after=validatePluginInventory(after);
    return receipt.outcome==="applied"&&after.status==="ready"&&after.sessionId===before.sessionId&&pluginEqual(after.stamp,receipt.afterStamp)&&
      pluginEqual(after.trustedSources,before.trustedSources)&&pluginEqual(after.offers,before.offers)&&
      pluginEqual(after.installed,pluginRowsAfter(before.installed,spec.pluginId,spec.expectedAfter))&&
      pluginEqual(after.rollbackCandidates,pluginRowsAfter(before.rollbackCandidates,spec.pluginId,spec.expectedRollback));
  }catch{return false}
}
export function pluginErrorKind(error){
  const name=typeof error==="string"?error:error instanceof Error?error.message:"";
  const kinds={
    "native plugin session not opened":"not-open",
    "native plugin file selection canceled":"canceled",
    "native plugin trust not approved":"denied",
    "native plugin review denied":"denied",
    "native plugin state changed; refresh":"stale",
    "native plugin review expired; refresh":"stale",
    "native plugin package or trust unverified":"unverified",
    "native plugin recovery required; management refused":"recovery",
    "native plugin capacity exceeded":"capacity",
    "native plugin management busy":"busy",
  };
  return Object.hasOwn(kinds,name)?kinds[name]:"unknown";
}
function pluginCap(s){s=validateSnapshot(s);if(s.capabilities.pluginManagement!==true)pluginError();return s;}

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
    async piSession(s,link,action,expected=null,text=null){
      const hex=x=>typeof x==="string"&&/^[a-f0-9]{64}$/.test(x);
      const address=typeof link==="string"&&/^http:\/\/127\.0\.0\.1:([1-9][0-9]{3,4})\/#([a-f0-9]{64})$/.exec(link);
      if(validateSnapshot(s).capabilities.piSession!==true || !address || +address[1]<1024 || +address[1]>65535 ||
         !["read","send","stop"].includes(action) || (action==="read"?expected!==null:!hex(expected)) ||
         (action==="send"?typeof text!=="string"||!text.trim()||text.length>4000:text!==null))invalid();
      const r=await invoke("pi_session_request",{link,action,expected,text});
      if(action!=="read"){
        if(!record(r)||r.accepted!==true)invalid();
        return {accepted:true};
      }
      const short=x=>typeof x==="string"&&x.length<=160;
      if(!record(r)||!hex(r.revision)||!short(r.provider)||!short(r.model)||typeof r.busy!=="boolean"||
         typeof r.pending!=="boolean"||!Array.isArray(r.tools)||r.tools.length>1024||!r.tools.every(short)||
         typeof r.partial!=="string"||r.partial.length>16000||!Array.isArray(r.rows)||r.rows.length>120||
         r.rows.some(row=>!record(row)||typeof row.label!=="string"||row.label.length>200||typeof row.text!=="string")||
         r.rows.reduce((n,row)=>n+row.text.length,0)>64001)invalid();
      const {revision,provider,model,busy,pending,tools,partial}=r;
      return {revision,provider,model,busy,pending,tools,partial,rows:r.rows.map(({label,text})=>({label,text}))};
    },
    async teamCatalogSetup(s){
      s=validateSnapshot(s);if(s.capabilities.teamSetup!==true)teamError();
      return validateTeamSetup(await invoke("get_team_catalog_setup",{}),s);
    },
    async enableTeamCatalog(s,known){
      s=validateSnapshot(s);known=validateTeamSetup(known,s);
      if(waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectRunBlocked(s)||known.teamEnabled||known.runtimeEnabled||s.runs.some(r=>r.phase!=="closed"))teamError();
      return teamEnableReceipt(await invoke("enable_team_catalog",{expectedRevision:s.revision}),known);
    },
    async teamExecutionSetup(s){
      s=validateSnapshot(s);if(s.capabilities.teamExecutionSetup!==true)teamError();
      return validateTeamExecutionSetup(await invoke("get_team_execution_setup",{}),s);
    },
    async enableTeamExecutionSetup(s,known){
      s=validateSnapshot(s);known=validateTeamExecutionSetup(known,s);
      if(waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectRunBlocked(s)||!known.teamEnabled||known.executionSetupEnabled||known.runtimeEnabled||s.runs.some(r=>r.phase!=="closed"))teamError();
      return executionSetupReceipt(await invoke("enable_team_execution_setup",{expectedRevision:s.revision}),known);
    },
    async readTeamMemberProfiles(s,setup){
      s=validateSnapshot(s);setup=validateTeamExecutionSetup(setup,s);
      const scope=teamCatalogScope(s);if(!scope||!setup.executionSetupEnabled)teamError();
      return validateTeamMemberProfiles(await invoke("read_team_member_profiles",scope),scope);
    },
    async bindTeamMemberProfile(s,setup,catalog,bindings,known,memberId,profileId){
      s=validateSnapshot(s);setup=validateTeamExecutionSetup(setup,s);
      const scope=teamCatalogScope(s),reactivate=projectReactivationAllowed(s);
      if(!scope||waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectProviderReadBlocked(s)||!setup.executionSetupEnabled||!setup.runtimeEnabled||s.runs.some(r=>r.phase!=="closed")||!validRevision(s.revision+1))teamError();
      catalog=validateTeamCatalog(catalog,scope,scope.expectedRevision,true);
      bindings=validateTeamMemberProfiles(bindings,scope);
      known=validateProviderProfiles(known,true,s.capabilities.modelLocalTransport===true,reactivate);
      const member=catalog.members.find(m=>m.id===memberId&&m.kind==="agent-seat"),
        profile=known.profiles.find(p=>p.id===profileId&&p.state==="enabled"&&p.transport!=="unavailable"),prior=bindings.bindings.find(row=>row.memberId===memberId);
      if(!known.runtimeEnabled||known.sessionUncertain||!positiveRevision(known.catalogRevision)||!member||!profile||
        reactivate&&(!prior||prior.memberRevision!==member.configRevision||prior.profileId!==profile.id||prior.model!==profile.model||
          prior.profileRevision>=profile.revision||prior.providerCatalogRevision>known.catalogRevision||
          profile.projectReactivationEligible!==true||activeModelProfile(known)?.id!==profile.id||known.activeProfileRevision!==profile.revision)||
        (prior&&prior.memberRevision===member.configRevision&&prior.providerCatalogRevision===known.catalogRevision&&prior.profileId===profile.id&&prior.profileRevision===profile.revision&&prior.model===profile.model))teamError();
      const payload={...scope,memberId,memberRevision:member.configRevision,expectedBindingRevision:prior?.bindingRevision??null,
        expectedProviderCatalogRevision:known.catalogRevision,profileId,profileRevision:profile.revision};
      const value=await invoke("bind_team_member_profile",payload);
      if(exact(value,["status","revision"])&&value.status==="denied"&&value.revision===s.revision)return {...value};
      if(!exact(value,["status","revision","binding","teamExecution"])||value.status!=="bound"||value.revision!==s.revision+1||value.teamExecution!==false)teamError();
      const binding=memberBinding(value.binding,scope,value.revision);
      if(binding.memberId!==memberId||binding.memberRevision!==member.configRevision||binding.bindingRevision!==value.revision||
        binding.providerCatalogRevision!==known.catalogRevision||binding.profileId!==profileId||binding.profileRevision!==profile.revision||binding.model!==profile.model)teamError();
      return {...value,binding};
    },
    async readTeamExecution(s,taskId){
      s=validateSnapshot(s);const scope=teamActionScope(s);if(!scope||!validId(taskId))teamError();
      return validateTeamExecution(await invoke("read_team_execution",{...scope,taskId}),s,taskId);
    },
    async pluginInventory(s){pluginCap(s);return validatePluginInventory(await invoke("get_plugin_inventory",{}));},
    async openPluginManagement(s){pluginCap(s);return validatePluginInventory(await invoke("open_plugin_management",{}));},
    async importPluginOffer(s,known,sourceId){
      pluginCap(s);known=validatePluginInventory(known);
      if(known.status!=="ready"||!known.trustedSources.some(source=>source.sourceId===sourceId))pluginError();
      const actual=validatePluginInventory(await invoke("import_plugin_offer",{sessionId:known.sessionId,sourceId}));
      if(actual.sessionId!==known.sessionId||!pluginEqual(actual.trustedSources,known.trustedSources))pluginError();
      if(actual.status==="needs_recovery")return actual;
      if(!pluginEqual(actual.stamp,known.stamp)||!pluginEqual(actual.installed,known.installed)||!pluginEqual(actual.rollbackCandidates,known.rollbackCandidates))pluginError();
      const before=new Map(known.offers.map(row=>[row.plugin_id,row])),after=new Map(actual.offers.map(row=>[row.plugin_id,row]));
      const changed=actual.offers.filter(row=>!pluginEqual(row,before.get(row.plugin_id)));
      if(!actual.offers.some(row=>row.source_id===sourceId)||known.offers.some(row=>!after.has(row.plugin_id))||changed.length>1||changed.some(row=>row.source_id!==sourceId))pluginError();
      return actual;
    },
    async reviewPluginChange(s,known,action,id,requestId){
      pluginCap(s);known=validatePluginInventory(known);
      if(!pluginOpaque(requestId))pluginError();
      const spec=pluginChangeSpec(known,action,id);
      const value=await invoke("review_plugin_change",{sessionId:known.sessionId,requestId,revision:known.stamp.revision,stateSha256:known.stamp.stateSha256,
        action,pluginId:id,expectedPreviousPackSha256:spec.expectedPreviousPackSha256,proposedNextPackSha256:spec.proposedNextPackSha256});
      return pluginActionReceipt(value,known,spec,requestId);
    },
    async closePluginManagement(s,known){
      pluginCap(s);known=validatePluginInventory(known);
      const value=await invoke("close_plugin_management",{sessionId:known.sessionId});
      if(!exact(value,["managementOnly","sessionClosed"])||value.managementOnly!==true||value.sessionClosed!==true)pluginError();
      return {...value};
    },
    async nativeLspStatus(s){
      s=validateSnapshot(s);if(s.capabilities.nativeLsp!==true)lspError();
      return validateNativeLspStatus(await invoke("get_native_lsp_status",{}),s);
    },
    async startNativeLsp(s,known){
      s=validateSnapshot(s);const scope=nativeLspScope(s);
      if(!scope||validateNativeLspStatus(known,s).phase!=="idle")lspError();
      const value=validateNativeLspStatus(await invoke("start_native_lsp",scope),s);
      if(value.phase!=="active"||value.document!==null)lspError();
      return value;
    },
    async chooseNativeLspDocument(s,known){
      s=validateSnapshot(s);const payload=lspSessionPayload(s,known,"active");
      const value=validateNativeLspStatus(await invoke("choose_native_lsp_document",payload),s);
      if(value.phase!=="document_ready"||value.sessionId!==known.sessionId||!value.document)lspError();
      return value;
    },
    async queryNativeLspHover(s,known,line,character){
      s=validateSnapshot(s);const payload=lspSessionPayload(s,known,"document_ready");
      if(!known.document||!known.hoverSupported||!lspPosition(line)||!lspPosition(character))lspError();
      const value=await invoke("query_native_lsp_hover",{...payload,line,character});
      const scope=nativeLspScope(s);
      if(!exact(value,["sessionId","workspaceId","workspaceEpoch","revision","line","character","text"])||
        !teamScopeMatch(value,scope)||value.sessionId!==known.sessionId||value.line!==line||value.character!==character||
        value.text!==null&&!lspText(value.text,32768))lspError();
      return {...value};
    },
    async stopNativeLsp(s,origin,known){
      s=validateSnapshot(s);origin=validateSnapshot(origin);
      const current=nativeLspScope(s),payload=lspSessionPayload(origin,known);
      if(!current||current.workspaceId!==payload.workspaceId||current.workspaceEpoch!==payload.workspaceEpoch||known.phase==="stopping")lspError();
      // Native stop uses the original retained session fence, not a new
      // catalog revision guessed by the renderer.
      const value=await invoke("stop_native_lsp",payload);
      if(!exact(value,["phase","stoppedSessionId","workspaceId","workspaceEpoch","revision","cleanupConfirmed"])||
        value.phase!=="idle"||value.stoppedSessionId!==payload.sessionId||value.workspaceId!==payload.workspaceId||
        value.workspaceEpoch!==payload.workspaceEpoch||value.revision!==payload.expectedRevision||value.cleanupConfirmed!==true)lspError();
      return {...value};
    },
    async projectTaskSetup(s){
      s=validateSnapshot(s);const scope=projectTaskScope(s);if(!scope)c5Error();
      return validateProjectTaskSetup(await invoke("get_project_task_setup",scope),s);
    },
    async readProjectTaskLink(s,taskId){
      s=validateSnapshot(s);const scope=projectTaskScope(s);
      if(!scope||!validId(taskId))c5Error();
      return validateProjectTaskLink(await invoke("read_project_task_link",{...scope,taskId}),s,taskId);
    },
    async reviewProjectTaskResult(s,known,decision){
      s=validateSnapshot(s);const scope=projectTaskScope(s),link=validateProjectTaskLink(known,s,known?.taskId),run=link.run;
      if(!scope||!run||run.stage!=="completed"||run.review!=="unreviewed"||!["accept","reject"].includes(decision)||
        projectTaskMutationBlocked(s)||projectRunBlocked(s)||!validRevision(s.revision+1))c5Error();
      const value=await invoke("review_project_task_result",{...scope,taskId:link.taskId,runId:run.runId,resultId:run.resultId,decision});
      if(!exact(value,["status","workspaceId","workspaceEpoch","taskId","runId","resultId","revision","review","reviewId"])||
        value.taskId!==link.taskId||value.runId!==run.runId||value.resultId!==run.resultId)c5Error();
      if(value.status==="denied"){
        if(!teamScopeMatch(value,scope)||value.review!=="unreviewed"||value.reviewId!==null)c5Error();
      }else if(value.status==="reviewed"){
        if(!teamScopeMatch(value,scope,s.revision+1)||value.review!==(decision==="accept"?"accepted":"rejected")||!validId(value.reviewId))c5Error();
      }else c5Error();
      return {...value};
    },
    async sendProjectTask(s,known,taskId,knownLink){
      s=validateSnapshot(s);const scope=projectTaskScope(s),setup=validateProjectTaskSetup(known,s),link=validateProjectTaskLink(knownLink,s,taskId);
      if(!scope||!setup.projectExecution||!setup.grantReady||projectTaskMutationBlocked(s)||projectRunBlocked(s)||
        !validId(taskId)||link.run!==null||s.runs.some(run=>run.phase!=="closed"))c5Error();
      return projectTaskReceipt(await invoke("send_project_task",{...scope,taskId}),s,taskId);
    },
    async cancelProjectTask(s,taskId){
      s=validateSnapshot(s);const scope=projectTaskScope(s);
      if(!scope||!validId(taskId))c5Error();
      const value=await invoke("cancel_project_task",{...scope,taskId});
      if(exact(value,["status","workspaceId","workspaceEpoch","taskId","expectedRevision","revision"])&&value.status==="stale-no-request"){
        if(value.workspaceId!==scope.workspaceId||value.workspaceEpoch!==scope.workspaceEpoch||value.taskId!==taskId||
          value.expectedRevision!==s.revision||!validRevision(value.revision)||value.revision<=s.revision)c5Error();
        return {...value};
      }
      if(!exact(value,["status","workspaceId","workspaceEpoch","taskId","revision"])||
        value.status!=="local-cancellation-requested"||!teamScopeMatch(value,scope)||value.taskId!==taskId)c5Error();
      return {...value};
    },
    async readProjectTaskStatus(s,runId){
      s=validateSnapshot(s);const scope=projectTaskScope(s);
      if(!scope||!validId(runId)||!s.runs.some(run=>run.id===runId&&run.workspaceId===scope.workspaceId&&run.workspaceEpoch===scope.workspaceEpoch))c5Error();
      return validateProjectTaskStatus(await invoke("read_project_task_status",{...scope,runId}),s,runId);
    },
    async readProjectTaskResult(s,status){
      s=validateSnapshot(s);const scope=projectTaskScope(s),known=validateProjectTaskStatus(status,s,status?.runId);
      if(!scope||known.stage!=="completed")c5Error();
      return validateProjectTaskResult(await invoke("read_project_task_result",{...scope,runId:known.runId}),s,known);
    },
    async readTeamWave(s,taskIds){
      s=validateSnapshot(s);const scope=teamWaveScope(s),ids=waveIds(taskIds);
      if(!scope)teamError();
      const value=await invoke("read_team_wave",{...scope,taskIds:ids});
      if(!exact(value,["workspaceId","workspaceEpoch","revision","rows"])||!teamScopeMatch(value,scope)||!Array.isArray(value.rows)||value.rows.length!==ids.length)teamError();
      const runs=new Set(),rows=value.rows.map((row,i)=>{
        if(!exact(row,["taskId","execution"])||row.taskId!==ids[i])teamError();
        const execution=validateTeamExecution(row.execution,s,ids[i]);
        if(execution&&runs.has(execution.runId))teamError();
        if(execution)runs.add(execution.runId);
        return {taskId:ids[i],execution};
      });
      return {...value,rows};
    },
    async sendTeamWave(s,tasks){
      s=validateSnapshot(s);const scope=teamWaveScope(s);
      if(!scope||waveMutationBlocked(s)||s.capabilities.runtime!==true||s.capabilities.teamCatalog!==true||s.runs.some(r=>r.phase!=="closed")||!Array.isArray(tasks)||tasks.length<1||tasks.length>6)teamError();
      const ids=waveIds(tasks.map(task=>task?.taskId)),items=tasks.map((task,i)=>{
        if(!exact(task,["taskId","bindingRevision"])||task.taskId!==ids[i]||!positiveRevision(task.bindingRevision)||task.bindingRevision>s.revision)teamError();
        return {taskId:task.taskId,bindingRevision:task.bindingRevision};
      });
      const revision=s.revision+2*items.length;
      if(!validRevision(revision))teamError();
      const value=await invoke("send_team_wave",{...scope,tasks:items});
      if(taskDenied(value,s))return {...value};
      if(!exact(value,["status","workspaceId","workspaceEpoch","revision","runs"])||value.status!=="admitted"||!teamScopeMatch(value,scope,revision)||!Array.isArray(value.runs)||value.runs.length!==ids.length)teamError();
      const runs=new Set(),rows=value.runs.map((run,i)=>{
        if(!exact(run,["taskId","runId","armRevision"])||run.taskId!==ids[i]||!validId(run.runId)||runs.has(run.runId)||s.runs.some(r=>r.id===run.runId)||run.armRevision!==s.revision+2*(i+1))teamError();
        runs.add(run.runId);return {...run};
      });
      return {...value,runs:rows};
    },
    async sendTeamTask(s,taskId,bindingRevision){
      s=validateSnapshot(s);const scope=teamActionScope(s);
      if(!scope||waveMutationBlocked(s)||!s.capabilities.runtime||s.capabilities.teamCatalog!==true||!validId(taskId)||!positiveRevision(bindingRevision)||bindingRevision>s.revision||s.runs.some(r=>r.phase!=="closed"))teamError();
      const value=await invoke("send_team_task",{...scope,taskId,bindingRevision});
      if(taskDenied(value,s))return {...value};
      const receipt=taskReceipt(value,s,"admitted",["taskId","runId"],2);
      if(receipt.taskId!==taskId||!validId(receipt.runId)||s.runs.some(r=>r.id===receipt.runId))teamError();
      return receipt;
    },
    async cancelTeamTask(s,known){
      s=validateSnapshot(s);const scope=teamActionScope(s),row=validateTeamExecution(known,s,known?.taskId);
      if(!scope||!s.capabilities.runtime||!row||row.phase!=="dispatch-uncertain"||row.cancelRequested)teamError();
      const value=await invoke("cancel_team_task",{...scope,taskId:row.taskId,runId:row.runId});
      // A definite native no-write refusal is not a lost acknowledgement.
      if(exact(value,["status","expectedRevision"])&&value.status==="stale"&&value.expectedRevision===s.revision)return {...value};
      return taskReceipt(value,s,"requested",[],1);
    },
    async reviewTeamResult(s,known,accept){
      s=validateSnapshot(s);const scope=teamActionScope(s),row=validateTeamExecution(known,s,known?.taskId);
      if(!scope||waveMutationBlocked(s)||!row||row.phase!=="closed"||row.cancelRequested||row.result?.review!=="unreviewed"||typeof accept!=="boolean"||s.runs.some(r=>r.phase!=="closed"))teamError();
      const value=await invoke("review_team_result",{...scope,taskId:row.taskId,runId:row.runId,resultId:row.result.id,accept});
      if(taskDenied(value,s))return {...value};
      const receipt=taskReceipt(value,s,"reviewed",["resultId","accepted"],1);
      if(receipt.resultId!==row.result.id||receipt.accepted!==accept)teamError();
      return receipt;
    },
    async priorTeamCandidates(s){
      s=validateSnapshot(s);const scope=teamActionScope(s);if(!scope||s.capabilities.runtime)teamError();
      return validatePriorTeamCandidates(await invoke("prior_team_candidates",scope),s);
    },
    async reconcilePriorTeam(s,candidates,taskId){
      s=validateSnapshot(s);const scope=teamActionScope(s),prior=validatePriorTeamCandidates(candidates,s);
      const row=prior.candidates.find(c=>c.taskId===taskId);if(!scope||!row)teamError();
      const value=await invoke("reconcile_prior_team",{...scope,taskId,runId:row.runId});
      if(taskDenied(value,s))return {...value};
      const receipt=taskReceipt(value,s,"closed",["taskId","runId","termination"],1);
      if(receipt.taskId!==taskId||receipt.runId!==row.runId||receipt.termination!==(row.phase==="queued"?"cancelled-before-dispatch":"remote-outcome-unknown"))teamError();
      return receipt;
    },
    async projectGrant(s){
      s=validateSnapshot(s);const scope=projectScope(s);if(!scope)projectError();
      return validateProjectGrant(await invoke("get_project_grant",scope),s);
    },
    async chooseProjectRoot(s){
      s=validateSnapshot(s);const scope=projectScope(s);if(!scope)projectError();
      const value=await invoke("choose_project_root",scope);
      if(exact(value,["status"])&&value.status==="denied")return {...value};
      if(!record(value)||value.status!=="granted")projectError();
      const {status,...grant}=value;
      return {status,...validateProjectGrant(grant,s)};
    },
    async listProjectDirectory(s,grant,components){
      const payload=projectPayload(s,grant,projectComponents(components));
      return validateProjectListing(await invoke("list_project_directory",payload),s,grant);
    },
    async readProjectText(s,grant,components){
      s=validateSnapshot(s);if(!["text","owned-area"].includes(projectAccessMode(s)))projectError();
      const payload=projectPayload(s,grant,projectComponents(components,false),false);
      return validateProjectText(await invoke("read_project_text",payload),s,grant);
    },
    async revokeProjectGrant(s,grant){
      const payload=projectPayload(s,grant),value=await invoke("revoke_project_grant",payload);
      if(!exact(value,["status","grantId","workspaceId","workspaceEpoch","revision"])||value.status!=="revoked"||
        !projectScopeMatches(value,projectScope(s))||value.grantId!==grant.grantId)projectError();
      return {...value};
    },
    async readTeamCatalog(s){
      s=validateSnapshot(s);const scope=teamCatalogScope(s);if(!scope)teamError();
      const manual=s.capabilities.teamManualLifecycle===true;
      validateTeamCapabilities(await invoke("get_team_catalog_capabilities",{}),scope,manual);
      return validateTeamCatalog(await invoke("read_team_catalog",scope),scope,scope.expectedRevision,manual);
    },
    async editTeamCatalog(s,view,edit){
      s=validateSnapshot(s);const scope=teamCatalogScope(s);if(!scope||waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectRunBlocked(s)||
        (s.capabilities.teamSetup===true&&s.runs.some(r=>r.phase!=="closed")))teamError();
      const manual=s.capabilities.teamManualLifecycle===true;
      const known=validateTeamCatalog(view,scope,scope.expectedRevision,manual),payload=teamEditPayload(edit,known,manual);
      validateTeamCapabilities(await invoke("get_team_catalog_capabilities",{}),scope,manual);
      return validateTeamReceipt(await invoke("edit_team_catalog",{scope,edit:payload}),scope,known,payload,manual);
    },
    async readTranscript(s,after=0,limit=100,prior=[],body=false){
      s=validateSnapshot(s);const scope=transcriptScope(s);
      if(!scope||!validRevision(after)||after>s.revision||!Number.isInteger(limit)||limit<1||limit>100||(prior.at(-1)?.revision??0)!==after)throw Error("transcript page unavailable");
      const page=await invoke("read_transcript",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,afterRevision:after,limit});
      return validateTranscriptPage(page,s,after,limit,prior,body);
    },
    async readTranscriptWindow(s,before,limit=100,body=false){
      s=validateSnapshot(s);const scope=transcriptScope(s);
      if(!scope||s.capabilities.transcriptWindow!==true||(before!==null&&(!validRevision(before)||before===0||before>s.revision))||
        !Number.isInteger(limit)||limit<1||limit>100)throw Error("native transcript window unavailable");
      const page=await invoke("read_transcript_window",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,beforeRevision:before,limit});
      return validateTranscriptWindow(page,s,before,limit,body);
    },
    async appendUserMessage(s,text,body=false){
      s=validateSnapshot(s);const scope=transcriptScope(s);
      if(!scope||waveMutationBlocked(s)||projectInitialMode(s))throw Error("transcript append unavailable");
      const receipt=await invoke("append_user_message",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,text:transcriptText(text,body)});
      return validateTranscriptReceipt(receipt,s);
    },
    async providerProfiles(s){
      s=validateSnapshot(s);if(s.capabilities.modelSetup!==true||waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectProviderReadBlocked(s))modelError();
      const actual=validateProviderProfiles(await invoke("get_provider_profiles",{}),s.capabilities.modelDisconnect===true,s.capabilities.modelLocalTransport===true,projectReactivationAllowed(s));
      if(actual.runtimeEnabled!==s.capabilities.runtime)modelError();
      return actual;
    },
    async getPurgeSettings(){
      const value=await invoke("get_purge_settings",{});
      if(!record(value)||Object.keys(value).length!==1||!Object.hasOwn(value,"settings"))modelError();
      return validatePurgeSettings(value.settings);
    },
    async previewPurgeSettings(settings,text){
      const result=await invoke("preview_purge_settings",{
        settings:validatePurgeSettings(settings),text:transcriptText(text,true)
      });
      if(!exact(result,["text","rewrites","presetInjected"])||
         typeof result.text!=="string"||/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(result.text)||
         result.text.includes("\0")||transcriptTextBytes(result.text)>1048576||
         !validRevision(result.rewrites)||typeof result.presetInjected!=="boolean")modelError();
      return {text:result.text,rewrites:result.rewrites,presetInjected:result.presetInjected};
    },
    async setPurgeSettings(settings){
      const normalized=validatePurgeSettings(settings),value=await invoke("set_purge_settings",{settings:normalized});
      if(!record(value)||Object.keys(value).length!==1||!Object.hasOwn(value,"settings"))modelError();
      return validatePurgeSettings(value.settings);
    },
    async enableModelRuntime(s,teamSetup){
      s=validateSnapshot(s);if(s.capabilities.modelSetup!==true||waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectProviderReadBlocked(s))modelError();
      if(projectInitialMode(s)){
        const actual=validateTeamExecutionSetup(teamSetup,s);
        if(!actual.teamEnabled||!actual.executionSetupEnabled||actual.runtimeEnabled)modelError();
      }
      return enableReceipt(await invoke("enable_model_runtime",{expectedRevision:s.revision}),s);
    },
    async listProviderModels(s,known,endpoint,listing,transport,credential){
      s=validateSnapshot(s);
      known=validateProviderProfiles(known,true,true);
      if(s.capabilities.modelListing!==true||!s.capabilities.runtime||!known.runtimeEnabled||
         known.sessionUncertain||s.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase))||
         typeof endpoint!=="string"||!endpoint.endsWith("/chat/completions")||
         listing!==endpoint.slice(0,-"/chat/completions".length)+"/models"||
         providerInputIssue(endpoint,"listing",credential===null?"anonymous":"bearer-required",credential,transport))modelError();
      const result=await invoke("list_provider_models",{expectedCatalogRevision:known.catalogRevision,endpoint,listing,transport,credential});
      if(exact(result,["status"])&&result.status==="denied")return {status:"denied"};
      if(!exact(result,["status","models"])||result.status!=="listed"||!Array.isArray(result.models)||
         result.models.length>512||new Set(result.models).size!==result.models.length||
         !result.models.every(id=>typeof id==="string"&&/^[A-Za-z0-9._:/@+-]{1,128}$/.test(id)))modelError();
      // Some upstream identifiers cannot be saved by the desktop catalog.
      return {status:"listed",models:result.models.filter(modelName)};
    },
    async createProviderProfile(known,endpoint,model,mode,credential,transport,s){
      if(s!==undefined&&(waveMutationBlocked(validateSnapshot(s))||projectTaskMutationBlocked(s)||projectSetupBlocked(s)))modelError();
      const supported=s!==undefined&&validateSnapshot(s).capabilities.modelLocalTransport===true;
      if((supported&&transport===undefined)||(!supported&&transport!==undefined))modelError();
      known=validateProviderProfiles(known,supported?true:undefined,supported);
      if(!known.runtimeEnabled||known.sessionUncertain===true||providerInputIssue(endpoint,model,mode,credential,transport))modelError();
      return activationReceipt(await invoke("create_provider_profile",{expectedCatalogRevision:known.catalogRevision,endpoint,model,mode,credential,...(supported?{transport}:{})}),known);
    },
    async activateProviderProfile(known,profileId,profileRevision,credential,s){
      if(s!==undefined&&(waveMutationBlocked(validateSnapshot(s))||projectTaskMutationBlocked(s)||projectProviderReadBlocked(s)))modelError();
      const supported=s!==undefined&&validateSnapshot(s).capabilities.modelLocalTransport===true,reactivate=projectReactivationAllowed(s);
      known=validateProviderProfiles(known,supported?true:undefined,supported,reactivate);
      const profile=known.profiles.find(p=>p.id===profileId&&p.revision===profileRevision&&p.state==="enabled");
      if(!known.runtimeEnabled||known.sessionUncertain===true||!profile||profile.transport==="unavailable"||
        reactivate&&profile.projectReactivationEligible!==true||providerCredentialIssue(profile.mode,credential))modelError();
      return activationReceipt(await invoke("activate_provider_profile",{expectedCatalogRevision:known.catalogRevision,profileId,profileRevision,credential,...(supported?{transport:profile.transport}:{})}),known,profile);
    },
    async setProviderProfileState(s,known,profileId,profileRevision,state){
      s=validateSnapshot(s);known=validateProviderProfiles(known,true,s.capabilities.modelLocalTransport===true);
      const p=known.profiles.find(p=>p.id===profileId&&p.revision===profileRevision);
      if(waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectSetupBlocked(s)||s.capabilities.modelProfileLifecycle!==true||!s.capabilities.runtime||!known.runtimeEnabled||known.sessionUncertain||
        s.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase))||
        !p||p.state==="removed"||p.state===state||!["enabled","disabled","removed"].includes(state)||
        !validRevision(known.catalogRevision+1)||!positiveRevision(p.revision+1))modelError();
      const value=await invoke("set_provider_profile_state",{expectedCatalogRevision:known.catalogRevision,profileId,profileRevision,state});
      if(exact(value,["status"])&&value.status==="denied")return {status:"denied"};
      if(!exact(value,["status","catalogRevision","profileId","profileRevision","state"])||value.status!=="state-changed"||
        value.catalogRevision!==known.catalogRevision+1||value.profileId!==profileId||value.profileRevision!==profileRevision+1||value.state!==state)modelError();
      return {...value};
    },
    async discoverProviderModels(s,known,destination){
      s=validateSnapshot(s);
      if(waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectSetupBlocked(s)||s.capabilities.modelDiscovery!==true||s.capabilities.runtime!==true||s.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase)))modelError();
      known=validateProviderProfiles(known,true,true);
      const profile=activeModelProfile(known);
      if(!profile||profile.mode!=="anonymous"||profile.credentialStatus!=="anonymous"||typeof destination!=="string"||destination.length>2048||
        providerInputIssue(destination,profile.model,"anonymous",null,profile.transport))modelError();
      const payload={expectedCatalogRevision:known.catalogRevision,profileId:profile.id,profileRevision:profile.revision,destination};
      const value=await invoke("discover_provider_models",payload);
      const fields=["status","catalogRevision","profileId","profileRevision"];
      if(!record(value)||value.catalogRevision!==known.catalogRevision||value.profileId!==profile.id||value.profileRevision!==profile.revision)modelError();
      if(value.status==="denied"&&exact(value,fields))return {...value};
      if(value.status==="unsupported-or-empty"&&exact(value,[...fields,"httpStatus"])&&Number.isInteger(value.httpStatus)&&
        ((value.httpStatus>=200&&value.httpStatus<300)||[404,405,501].includes(value.httpStatus)))return {...value};
      if(value.status!=="listed"||!exact(value,[...fields,"modelIds"])||!Array.isArray(value.modelIds)||value.modelIds.length===0||value.modelIds.length>512||
        value.modelIds.some(id=>typeof id!=="string"||!/^[A-Za-z0-9._:/@+-]{1,128}$/.test(id))||new Set(value.modelIds).size!==value.modelIds.length)modelError();
      return {...value,modelIds:[...value.modelIds]};
    },
    async disconnectProvider(s,known){
      s=validateSnapshot(s);known=validateProviderProfiles(known,s.capabilities.modelDisconnect===true,s.capabilities.modelLocalTransport===true);
      const profile=activeModelProfile(known);
      if(waveMutationBlocked(s)||projectTaskMutationBlocked(s)||projectSetupBlocked(s)||s.capabilities.modelSetup!==true||s.capabilities.runtime!==true||s.capabilities.modelDisconnect!==true||!profile)modelError();
      const value=await invoke("forget_provider_credential",{expectedCatalogRevision:known.catalogRevision,profileId:profile.id,profileRevision:profile.revision});
      if(exact(value,["status"])&&value.status==="denied")return {status:"denied"};
      if(!exact(value,["status","catalogRevision","profileId","profileRevision"])||value.status!=="disconnected"||
        value.catalogRevision!==known.catalogRevision||value.profileId!==profile.id||value.profileRevision!==profile.revision)modelError();
      return {...value};
    },
    async sendModelMessage(s,userMessageId,known){
      s=validateSnapshot(s);const scope=modelScope(s),profile=activeModelProfile(validateProviderProfiles(known,s.capabilities.modelDisconnect===true,s.capabilities.modelLocalTransport===true));
      if(projectInitialMode(s)||waveMutationBlocked(s)||!validId(userMessageId)||!profile)modelError();
      return admissionReceipt(await invoke("send_model_message",{...scope,userMessageId,profileId:profile.id,profileRevision:profile.revision}),s,userMessageId);
    },
    async readModelRunStatus(s,userMessageId){
      const scope=modelScope(s,false);if(!validId(userMessageId))modelError();
      return validateModelStatus(await invoke("read_model_run_status",{...scope,userMessageId}),s,userMessageId);
    },
    async priorModelRecoveryCandidates(s){
      const scope=recoveryScope(s);
      return validatePriorModelRecovery(await invoke("prior_model_recovery_candidates",scope),s);
    },
    async closePriorModelRun(s,known,runId,userMessageId){
      const scope=recoveryScope(s);
      const candidate=validatePriorModelRecovery(known,s).candidates.find(c=>c.runId===runId&&c.userMessageId===userMessageId);
      if(!candidate)modelError();
      return recoveryReceipt(await invoke("close_prior_model_run",{...scope,runId,userMessageId}),scope,candidate);
    },
    async cancelModelRun(s,status){
      const scope=modelScope(s);status=validateModelStatus(status,s,status?.userMessageId);
      if(!status||status.phase!=="dispatch-uncertain"||status.cancelRequested)modelError();
      const value=await invoke("cancel_model_run",{...scope,runId:status.runId});
      if(!exact(value,["status","revision"])||value.status!=="requested"||value.revision!==scope.expectedRevision+1)modelError();
      return {...value};
    },
    async createWorkspace(s,value){
      s=validateSnapshot(s);
      if(waveMutationBlocked(s)||!workspaceManagementAllowed(s))throw Error("workspace creation unavailable");
      const title=workspaceTitle(value),known=new Set(s.workspaces.map(w=>w.id));
      return mutate(s,"create_workspace",{title},next=>next.workspaces.some(w=>!known.has(w.id)&&w.title===title));
    },
    // Sidebar create+open needs a unique actual new scope, not a title guess.
    async createWorkspaceForChat(s,value){
      s=validateSnapshot(s);
      if(waveMutationBlocked(s)||!workspaceManagementAllowed(s)||s.capabilities.modelSetup!==true||s.capabilities.transcript!==true||s.runs.some(r=>r.phase!=="closed")||s.workspaces.length>=1000||s.revision>=Number.MAX_SAFE_INTEGER)throw Error("workspace chat unavailable");
      const title=workspaceTitle(value),known=new Map(s.workspaces.map(w=>[w.id,w]));
      await invoke("create_workspace",{title,expectedRevision:s.revision});
      const next=await snapshot(),added=next.workspaces.filter(w=>!known.has(w.id));
      if(next.revision!==s.revision+1||next.workspaces.length!==s.workspaces.length+1||added.length!==1||added[0].title!==title||
        next.capabilities.modelSetup!==true||next.capabilities.transcript!==true||!workspaceManagementAllowed(next)||next.selectedWorkspaceId!==s.selectedWorkspaceId||next.workspaces.some(w=>known.has(w.id)&&(known.get(w.id).workspaceEpoch!==w.workspaceEpoch||known.get(w.id).title!==w.title)))throw Error("new workspace scope unconfirmed");
      return {snapshot:next,workspace:added[0]};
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
