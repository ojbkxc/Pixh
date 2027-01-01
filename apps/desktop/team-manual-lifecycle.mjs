/** Pure local human-task tracking wire policy. No host calls or execution authority.
 * Consumers must first validate native scope, base task fields, membership and
 * dependency graph using the existing team catalog validator.
 */
const fail=()=>{throw Error("invalid native human task lifecycle")};
const own=(x,k)=>Object.hasOwn(x,k);
const positiveAtMost=(n,max)=>Number.isSafeInteger(n)&&n>0&&n<=max;
const started=t=>own(t,"manualStartedRevision");
const canceled=t=>own(t,"manualCanceledRevision");
const terminal=t=>t.manualCompletedRevision!==null||canceled(t);

export function manualLifecycleProjection(task,enabled,revision){
  const hasStarted=started(task),hasCanceled=canceled(task);
  if(!hasStarted&&!hasCanceled)return {};
  if(enabled!==true||task.kind!=="human-manual"||!positiveAtMost(task.modifiedRevision,revision))fail();
  const start=task.manualStartedRevision,stop=task.manualCanceledRevision;
  if(hasStarted&&(!positiveAtMost(start,task.modifiedRevision)||start<=task.assignmentRevision||
      start<=task.dependencyRevision||task.assignee===null))fail();
  if(hasCanceled&&(!positiveAtMost(stop,task.modifiedRevision)||stop!==task.modifiedRevision||
      stop<=task.assignmentRevision||stop<=task.dependencyRevision||
      task.manualCompletedRevision!==null||(hasStarted&&start>=stop)))fail();
  if(hasStarted&&!hasCanceled){
    if(task.manualCompletedRevision===null&&start!==task.modifiedRevision)fail();
    if(task.manualCompletedRevision!==null&&start>=task.manualCompletedRevision)fail();
  }
  return {...(hasStarted?{manualStartedRevision:start}:{}),...(hasCanceled?{manualCanceledRevision:stop}:{})};
}

export function manualLifecycleStatus(task,blocked){
  if((started(task)||task.manualCompletedRevision!==null)&&(task.assignee===null||blocked.length))fail();
  if(task.manualCompletedRevision!==null)return "manual-completed";
  if(canceled(task))return "manual-canceled";
  if(started(task))return "manual-in-progress";
  if(blocked.length)return "dependency-blocked";
  if(task.assignee===null)return "unassigned";
  return task.kind==="human-manual"?"ready-manual":"execution-prerequisites-met";
}

export function manualTaskMutable(task){
  return !terminal(task)&&!started(task);
}

export function manualTransitionPayload(edit,task,enabled){
  if(enabled!==true||!task||task.kind!=="human-manual"||edit?.taskId!==task.id||
     !["start-human-task","cancel-human-task"].includes(edit?.type)||
     !Object.keys(edit).every(k=>["type","taskId","expectedTaskRevision"].includes(k))||
     (own(edit,"expectedTaskRevision")&&edit.expectedTaskRevision!==task.modifiedRevision)||
     terminal(task)||!positiveAtMost(task.modifiedRevision,Number.MAX_SAFE_INTEGER))fail();
  if(edit.type==="start-human-task"&&(task.status!=="ready-manual"||started(task)||task.assignee===null||task.blockedBy.length))fail();
  return {type:edit.type,taskId:task.id,expectedTaskRevision:task.modifiedRevision};
}

function equalValue(a,b){
  if(a===b)return true;
  if(a===null||b===null||typeof a!=="object"||typeof b!=="object")return false;
  if(Array.isArray(a)!==Array.isArray(b))return false;
  const keys=Object.keys(a);
  return keys.length===Object.keys(b).length&&keys.every(k=>own(b,k)&&equalValue(a[k],b[k]));
}

// Both snapshots are already validated. A positive local lifecycle receipt
// must change exactly the target task, with no unrelated state or run claim.
export function manualTransitionReceiptMatches(oldView,nextView,edit,disposition,enabled){
  const old=oldView.tasks.find(t=>t.id===edit.taskId);
  if(!old||disposition!=="committed"||oldView.workspaceId!==nextView.workspaceId||
     oldView.workspaceEpoch!==nextView.workspaceEpoch||nextView.revision!==oldView.revision+1||
     !equalValue(oldView.members,nextView.members)||oldView.tasks.length!==nextView.tasks.length)return false;
  let exact;
  try{exact=manualTransitionPayload(edit,old,enabled)}catch{return false}
  if(!equalValue(exact,edit))return false;
  const revision=nextView.revision;
  const expected=edit.type==="start-human-task"
    ?{...old,modifiedRevision:revision,status:"manual-in-progress",manualStartedRevision:revision}
    :{...old,modifiedRevision:revision,status:"manual-canceled",manualCanceledRevision:revision};
  return oldView.tasks.every((task,i)=>equalValue(nextView.tasks[i],task.id===old.id?expected:task));
}
