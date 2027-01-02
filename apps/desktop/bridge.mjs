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
  if(s?.capabilities && Object.hasOwn(s.capabilities,"modelListing") &&
    (typeof s.capabilities.modelListing!=="boolean" ||
      (s.capabilities.modelListing && s.capabilities.modelLocalTransport!==true)))invalid();
  if(!record(s)||s.schema!==1||!Number.isSafeInteger(s.revision)||s.revision<0||!Array.isArray(s.workspaces)||s.workspaces.length>1000||!Array.isArray(s.runs)||s.runs.length>10000||!record(s.capabilities)||typeof s.capabilities.runtime!=="boolean"||typeof s.capabilities.teams!=="boolean"||("workspaces" in s.capabilities&&typeof s.capabilities.workspaces!=="boolean")||("transcript" in s.capabilities&&typeof s.capabilities.transcript!=="boolean")||("transcriptWindow" in s.capabilities&&typeof s.capabilities.transcriptWindow!=="boolean")||(s.capabilities.transcriptWindow===true&&(s.capabilities.transcript!==true||s.capabilities.modelSetup!==true))||("teamCatalog" in s.capabilities&&typeof s.capabilities.teamCatalog!=="boolean")||("modelSetup" in s.capabilities&&typeof s.capabilities.modelSetup!=="boolean")||("modelRecovery" in s.capabilities&&typeof s.capabilities.modelRecovery!=="boolean")||("modelLocalTransport" in s.capabilities&&typeof s.capabilities.modelLocalTransport!=="boolean")||(s.capabilities.modelLocalTransport===true&&(s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true))||("modelDisconnect" in s.capabilities&&typeof s.capabilities.modelDisconnect!=="boolean")||("modelProfileLifecycle" in s.capabilities&&typeof s.capabilities.modelProfileLifecycle!=="boolean")||(s.capabilities.modelProfileLifecycle===true&&(s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true))||("projectReadOnly" in s.capabilities&&typeof s.capabilities.projectReadOnly!=="boolean")||("teamExecutionActions" in s.capabilities&&typeof s.capabilities.teamExecutionActions!=="boolean")||(s.capabilities.teamExecutionActions===true&&s.capabilities.teamExecutionSetup!==true)||("teamExecutionSetup" in s.capabilities&&typeof s.capabilities.teamExecutionSetup!=="boolean")||(s.capabilities.teamExecutionSetup===true&&(s.capabilities.teamSetup!==true||s.capabilities.modelSetup!==true||s.capabilities.modelDisconnect!==true))||("teamSetup" in s.capabilities&&typeof s.capabilities.teamSetup!=="boolean")||("teamManualLifecycle" in s.capabilities&&typeof s.capabilities.teamManualLifecycle!=="boolean")||(s.capabilities.teamManualLifecycle===true&&s.capabilities.teamCatalog!==true)||(s.capabilities.teamSetup===true&&s.capabilities.modelSetup!==true)||(s.capabilities.teamSetup===true&&s.capabilities.teamCatalog===true&&s.capabilities.teamManualLifecycle!==true)||(s.capabilities.modelDisconnect===true&&s.capabilities.modelSetup!==true)||(s.capabilities.modelRecovery===true&&(s.capabilities.modelSetup!==true||s.capabilities.transcript!==true)))invalid();
  const workspaceIds=new Map(),runIds=new Set();
  for(const w of s.workspaces){if(!record(w)||!validId(w.id)||workspaceIds.has(w.id)||!validId(w.workspaceEpoch)||!validTitle(w.title))invalid();workspaceIds.set(w.id,w.workspaceEpoch)}
  if(s.selectedWorkspaceId!==null&&!workspaceIds.has(s.selectedWorkspaceId))invalid();
  for(const r of s.runs){if(!record(r)||!validId(r.id)||runIds.has(r.id)||(!workspaceIds.has(r.workspaceId)||workspaceIds.get(r.workspaceId)!==r.workspaceEpoch)||!["queued","dispatch-uncertain","running","stopping","closed"].includes(r.phase)||typeof r.cancelRequested!=="boolean"||!["none","unreviewed","accepted","rejected"].includes(r.resultState))invalid();runIds.add(r.id)}
  // Copy only known fields; never expose incidental host metadata to view.
  return {schema:1,revision:s.revision,workspaces:s.workspaces.map(w=>({id:w.id,workspaceEpoch:w.workspaceEpoch,title:w.title})),selectedWorkspaceId:s.selectedWorkspaceId,runs:s.runs.map(r=>({id:r.id,workspaceId:r.workspaceId,workspaceEpoch:r.workspaceEpoch,phase:r.phase,cancelRequested:r.cancelRequested,resultState:r.resultState})),capabilities:{runtime:s.capabilities.runtime,teams:s.capabilities.teams,...("workspaces" in s.capabilities?{workspaces:s.capabilities.workspaces}:{}),...("transcript" in s.capabilities?{transcript:s.capabilities.transcript}:{}),...("transcriptWindow" in s.capabilities?{transcriptWindow:s.capabilities.transcriptWindow}:{}),...("teamCatalog" in s.capabilities?{teamCatalog:s.capabilities.teamCatalog}:{}),...("modelSetup" in s.capabilities?{modelSetup:s.capabilities.modelSetup}:{}),...("modelRecovery" in s.capabilities?{modelRecovery:s.capabilities.modelRecovery}:{}),...("modelListing" in s.capabilities?{modelListing:s.capabilities.modelListing}:{}),...("modelLocalTransport" in s.capabilities?{modelLocalTransport:s.capabilities.modelLocalTransport}:{}),...("modelDisconnect" in s.capabilities?{modelDisconnect:s.capabilities.modelDisconnect}:{}),...("modelProfileLifecycle" in s.capabilities?{modelProfileLifecycle:s.capabilities.modelProfileLifecycle}:{}),...("projectReadOnly" in s.capabilities?{projectReadOnly:s.capabilities.projectReadOnly}:{}),...("teamExecutionActions" in s.capabilities?{teamExecutionActions:s.capabilities.teamExecutionActions}:{}),...("teamExecutionSetup" in s.capabilities?{teamExecutionSetup:s.capabilities.teamExecutionSetup}:{}),...("teamSetup" in s.capabilities?{teamSetup:s.capabilities.teamSetup}:{}),...("teamManualLifecycle" in s.capabilities?{teamManualLifecycle:s.capabilities.teamManualLifecycle}:{})}};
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
  if(s?.capabilities?.teamExecutionActions!==true)return null;
  const w=s.workspaces.find(x=>x.id===s.selectedWorkspaceId);
  return w?{workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,expectedRevision:s.revision}:null;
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
export function projectScope(s){
  if(s?.capabilities?.projectReadOnly!==true)return null;
  const w=s.workspaces.find(x=>x.id===s.selectedWorkspaceId);
  return w?{workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,expectedRevision:s.revision}:null;
}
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
export function validateProviderProfiles(value,requireSessionUncertain,requireTransport){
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
    if(!exact(p,["id","revision","model","mode","state","credentialStatus",...(hasTransport?["transport"]:[])])||!validId(p.id)||ids.has(p.id)||!positiveRevision(p.revision)||!modelName(p.model)||!profileMode(p.mode)||
      !["enabled","disabled","removed"].includes(p.state)||!["anonymous","missing","ready"].includes(p.credentialStatus)||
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
    async teamCatalogSetup(s){
      s=validateSnapshot(s);if(s.capabilities.teamSetup!==true)teamError();
      return validateTeamSetup(await invoke("get_team_catalog_setup",{}),s);
    },
    async enableTeamCatalog(s,known){
      s=validateSnapshot(s);known=validateTeamSetup(known,s);
      if(known.teamEnabled||known.runtimeEnabled||s.runs.some(r=>r.phase!=="closed"))teamError();
      return teamEnableReceipt(await invoke("enable_team_catalog",{expectedRevision:s.revision}),known);
    },
    async teamExecutionSetup(s){
      s=validateSnapshot(s);if(s.capabilities.teamExecutionSetup!==true)teamError();
      return validateTeamExecutionSetup(await invoke("get_team_execution_setup",{}),s);
    },
    async enableTeamExecutionSetup(s,known){
      s=validateSnapshot(s);known=validateTeamExecutionSetup(known,s);
      if(!known.teamEnabled||known.executionSetupEnabled||known.runtimeEnabled||s.runs.some(r=>r.phase!=="closed"))teamError();
      return executionSetupReceipt(await invoke("enable_team_execution_setup",{expectedRevision:s.revision}),known);
    },
    async readTeamMemberProfiles(s,setup){
      s=validateSnapshot(s);setup=validateTeamExecutionSetup(setup,s);
      const scope=teamCatalogScope(s);if(!scope||!setup.executionSetupEnabled)teamError();
      return validateTeamMemberProfiles(await invoke("read_team_member_profiles",scope),scope);
    },
    async bindTeamMemberProfile(s,setup,catalog,bindings,known,memberId,profileId){
      s=validateSnapshot(s);setup=validateTeamExecutionSetup(setup,s);
      const scope=teamCatalogScope(s);
      if(!scope||!setup.executionSetupEnabled||!setup.runtimeEnabled||s.runs.some(r=>r.phase!=="closed")||!validRevision(s.revision+1))teamError();
      catalog=validateTeamCatalog(catalog,scope,scope.expectedRevision,true);
      bindings=validateTeamMemberProfiles(bindings,scope);
      known=validateProviderProfiles(known,true,s.capabilities.modelLocalTransport===true);
      const member=catalog.members.find(m=>m.id===memberId&&m.kind==="agent-seat"),
        profile=known.profiles.find(p=>p.id===profileId&&p.state==="enabled"&&p.transport!=="unavailable"),prior=bindings.bindings.find(row=>row.memberId===memberId);
      if(!known.runtimeEnabled||known.sessionUncertain||!positiveRevision(known.catalogRevision)||!member||!profile||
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
    async sendTeamTask(s,taskId,bindingRevision){
      s=validateSnapshot(s);const scope=teamActionScope(s);
      if(!scope||!s.capabilities.runtime||s.capabilities.teamCatalog!==true||!validId(taskId)||!positiveRevision(bindingRevision)||bindingRevision>s.revision||s.runs.some(r=>r.phase!=="closed"))teamError();
      const value=await invoke("send_team_task",{...scope,taskId,bindingRevision});
      if(taskDenied(value,s))return {...value};
      const receipt=taskReceipt(value,s,"admitted",["taskId","runId"],2);
      if(receipt.taskId!==taskId||!validId(receipt.runId)||s.runs.some(r=>r.id===receipt.runId))teamError();
      return receipt;
    },
    async cancelTeamTask(s,known){
      s=validateSnapshot(s);const scope=teamActionScope(s),row=validateTeamExecution(known,s,known?.taskId);
      if(!scope||!s.capabilities.runtime||!row||row.phase!=="dispatch-uncertain"||row.cancelRequested)teamError();
      return taskReceipt(await invoke("cancel_team_task",{...scope,taskId:row.taskId,runId:row.runId}),s,"requested",[],1);
    },
    async reviewTeamResult(s,known,accept){
      s=validateSnapshot(s);const scope=teamActionScope(s),row=validateTeamExecution(known,s,known?.taskId);
      if(!scope||!row||row.phase!=="closed"||row.cancelRequested||row.result?.review!=="unreviewed"||typeof accept!=="boolean"||s.runs.some(r=>r.phase!=="closed"))teamError();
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
      s=validateSnapshot(s);const scope=teamCatalogScope(s);if(!scope||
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
      if(!scope)throw Error("transcript append unavailable");
      const receipt=await invoke("append_user_message",{workspaceId:scope.id,workspaceEpoch:scope.workspaceEpoch,expectedRevision:s.revision,text:transcriptText(text,body)});
      return validateTranscriptReceipt(receipt,s);
    },
    async providerProfiles(s){
      s=validateSnapshot(s);if(s.capabilities.modelSetup!==true)modelError();
      const actual=validateProviderProfiles(await invoke("get_provider_profiles",{}),s.capabilities.modelDisconnect===true,s.capabilities.modelLocalTransport===true);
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
    async enableModelRuntime(s){
      s=validateSnapshot(s);if(s.capabilities.modelSetup!==true)modelError();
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
      const supported=s!==undefined&&validateSnapshot(s).capabilities.modelLocalTransport===true;
      if((supported&&transport===undefined)||(!supported&&transport!==undefined))modelError();
      known=validateProviderProfiles(known,supported?true:undefined,supported);
      if(!known.runtimeEnabled||known.sessionUncertain===true||providerInputIssue(endpoint,model,mode,credential,transport))modelError();
      return activationReceipt(await invoke("create_provider_profile",{expectedCatalogRevision:known.catalogRevision,endpoint,model,mode,credential,...(supported?{transport}:{})}),known);
    },
    async activateProviderProfile(known,profileId,profileRevision,credential,s){
      const supported=s!==undefined&&validateSnapshot(s).capabilities.modelLocalTransport===true;
      known=validateProviderProfiles(known,supported?true:undefined,supported);
      const profile=known.profiles.find(p=>p.id===profileId&&p.revision===profileRevision&&p.state==="enabled");
      if(!known.runtimeEnabled||known.sessionUncertain===true||!profile||profile.transport==="unavailable"||providerCredentialIssue(profile.mode,credential))modelError();
      return activationReceipt(await invoke("activate_provider_profile",{expectedCatalogRevision:known.catalogRevision,profileId,profileRevision,credential,...(supported?{transport:profile.transport}:{})}),known,profile);
    },
    async setProviderProfileState(s,known,profileId,profileRevision,state){
      s=validateSnapshot(s);known=validateProviderProfiles(known,true,s.capabilities.modelLocalTransport===true);
      const p=known.profiles.find(p=>p.id===profileId&&p.revision===profileRevision);
      if(s.capabilities.modelProfileLifecycle!==true||!s.capabilities.runtime||!known.runtimeEnabled||known.sessionUncertain||
        s.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase))||
        !p||p.state==="removed"||p.state===state||!["enabled","disabled","removed"].includes(state)||
        !validRevision(known.catalogRevision+1)||!positiveRevision(p.revision+1))modelError();
      const value=await invoke("set_provider_profile_state",{expectedCatalogRevision:known.catalogRevision,profileId,profileRevision,state});
      if(exact(value,["status"])&&value.status==="denied")return {status:"denied"};
      if(!exact(value,["status","catalogRevision","profileId","profileRevision","state"])||value.status!=="state-changed"||
        value.catalogRevision!==known.catalogRevision+1||value.profileId!==profileId||value.profileRevision!==profileRevision+1||value.state!==state)modelError();
      return {...value};
    },
    async disconnectProvider(s,known){
      s=validateSnapshot(s);known=validateProviderProfiles(known,s.capabilities.modelDisconnect===true,s.capabilities.modelLocalTransport===true);
      const profile=activeModelProfile(known);
      if(s.capabilities.modelSetup!==true||s.capabilities.runtime!==true||s.capabilities.modelDisconnect!==true||!profile)modelError();
      const value=await invoke("forget_provider_credential",{expectedCatalogRevision:known.catalogRevision,profileId:profile.id,profileRevision:profile.revision});
      if(exact(value,["status"])&&value.status==="denied")return {status:"denied"};
      if(!exact(value,["status","catalogRevision","profileId","profileRevision"])||value.status!=="disconnected"||
        value.catalogRevision!==known.catalogRevision||value.profileId!==profile.id||value.profileRevision!==profile.revision)modelError();
      return {...value};
    },
    async sendModelMessage(s,userMessageId,known){
      s=validateSnapshot(s);const scope=modelScope(s),profile=activeModelProfile(validateProviderProfiles(known,s.capabilities.modelDisconnect===true,s.capabilities.modelLocalTransport===true));
      if(!validId(userMessageId)||!profile)modelError();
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
      if(!workspaceManagementAllowed(s))throw Error("workspace creation unavailable");
      const title=workspaceTitle(value),known=new Set(s.workspaces.map(w=>w.id));
      return mutate(s,"create_workspace",{title},next=>next.workspaces.some(w=>!known.has(w.id)&&w.title===title));
    },
    // Sidebar create+open needs a unique actual new scope, not a title guess.
    async createWorkspaceForChat(s,value){
      s=validateSnapshot(s);
      if(!workspaceManagementAllowed(s)||s.capabilities.modelSetup!==true||s.capabilities.transcript!==true||s.runs.some(r=>r.phase!=="closed")||s.workspaces.length>=1000||s.revision>=Number.MAX_SAFE_INTEGER)throw Error("workspace chat unavailable");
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
