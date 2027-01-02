import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,projectTaskScope,validateProjectTaskSetup,validateProjectTaskStatus,validateProjectTaskLink,validateProjectTaskResult,workspaceManagementAllowed,queueAllowed,teamActionScope} from "./bridge.mjs";
const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Project"}],selectedWorkspaceId:"1",runs:[],
  capabilities:{runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,
    teamSetup:true,teamCatalog:true,teamManualLifecycle:true,teamExecutionSetup:true,teamExecutionActions:true,projectReadOnly:true,
    storageCompatibleV7ProjectInitial:true,projectTaskExecution:true,projectTaskMutationBlocked:false,projectTaskSetupAllowed:true,projectTaskRunIdle:true,projectTaskReactivationAllowed:false}};
const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:8};
const setup={revision:8,projectExecution:true,grantReady:true};
const emptyLink={workspaceId:"1",workspaceEpoch:"7",taskId:"5",revision:8,run:null};
const closed={...s,revision:16,runs:[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"closed",cancelRequested:false,resultState:"unreviewed"}],capabilities:{...s.capabilities,projectTaskSetupAllowed:false,projectTaskReactivationAllowed:true}};
const terminal={workspaceId:"1",workspaceEpoch:"7",runId:"20",revision:16,stage:"completed",cancelObserved:false,revocationObserved:false,resultId:"21",review:"unreviewed",reviewId:null};
const result={workspaceId:"1",workspaceEpoch:"7",runId:"20",revision:16,resultId:"21",text:"实际最终回复"};
test("C5 mode is exact and exclusive; no ordinary workspace, transcript, queue or team dispatch",async()=>{
  assert.deepEqual(projectTaskScope(validateSnapshot(s)),scope);
  assert.equal(workspaceManagementAllowed(s),false);
  assert.equal(queueAllowed(s),false);
  assert.equal(teamActionScope(s),null);
  for(const capabilities of [
    {...s.capabilities,storageCompatibleV7Team:true},{...s.capabilities,storageCompatibleV7ProjectInitial:false},{...s.capabilities,projectMetadata:true},
    {...s.capabilities,projectOwnedArea:true},{...s.capabilities,projectTaskMutationBlocked:"false"},{...s.capabilities,projectTaskRunIdle:false},
    {...s.capabilities,projectTaskExecution:false},{...s.capabilities,teamExecutionWave:true,teamWaveMutationBlocked:false}
  ])assert.throws(()=>validateSnapshot({...s,capabilities}));
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);throw Error("unexpected invocation")}});
  await assert.rejects(b.createWorkspace(s,"Other"));
  await assert.rejects(b.selectWorkspace({...s,workspaces:[...s.workspaces,{id:"2",workspaceEpoch:"8",title:"Other"}]},"2"));
  await assert.rejects(b.appendUserMessage(s,"fixture",true));
  await assert.rejects(b.queue(s));
  await assert.rejects(b.sendTeamTask(s,"5",7));
  assert.equal(calls.length,0);
});
test("C5 task receipt has no raw approval/grant/body authority, and exact terminal result readback",async()=>{
  let reply=setup;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.projectTaskSetup(s),setup);
  assert.deepEqual(calls.at(-1),["get_project_task_setup",scope]);
  for(const bad of [{...setup,revision:9},{...setup,projectExecution:false},{...setup,grantReady:"yes"},{...setup,grantId:"1"}])
    assert.throws(()=>validateProjectTaskSetup(bad,s));
  await assert.rejects(b.sendProjectTask(s,{...setup,grantReady:false},"5",emptyLink));
  const completed={status:"completed",workspaceId:"1",workspaceEpoch:"7",taskId:"5",runId:"20",revision:16,resultId:"21"};
  reply=completed;assert.deepEqual(await b.sendProjectTask(s,setup,"5",emptyLink),completed);
  assert.deepEqual(calls.at(-1),["send_project_task",{...scope,taskId:"5"}]);
  for(const invalid of [{...completed,taskId:"6"},{...completed,revision:8},{...completed,runId:"0"},{...completed,workspaceEpoch:"8"},{...completed,text:"exposed"}]){
    reply=invalid;await assert.rejects(b.sendProjectTask(s,setup,"5",emptyLink));
  }
  reply={status:"denied-before-admission",workspaceId:"1",workspaceEpoch:"7",taskId:"5",revision:8};
  assert.deepEqual(await b.sendProjectTask(s,setup,"5",emptyLink),reply);
  reply={...reply,status:"cancelled-before-admission"};
  assert.deepEqual(await b.sendProjectTask(s,setup,"5",emptyLink),reply);
  for(const bad of [{...reply,runId:"20"},{...reply,revision:9}]){reply=bad;await assert.rejects(b.sendProjectTask(s,setup,"5",emptyLink));}

  reply=terminal;assert.deepEqual(await b.readProjectTaskStatus(closed,"20"),terminal);
  assert.deepEqual(calls.at(-1),["read_project_task_status",{...scope,expectedRevision:16,runId:"20"}]);
  reply=result;assert.deepEqual(await b.readProjectTaskResult(closed,terminal),result);
  assert.deepEqual(calls.at(-1),["read_project_task_result",{...scope,expectedRevision:16,runId:"20"}]);
  for(const invalid of [{...terminal,revision:15},{...terminal,resultId:null},{...terminal,stage:"disclosure-armed"},{...terminal,rawResult:"file"}])
    assert.throws(()=>validateProjectTaskStatus(invalid,closed,"20"));
  for(const invalid of [{...result,resultId:"22"},{...result,revision:15},{...result,text:"\0"},{...result,text:"x".repeat(262145)}])
    assert.throws(()=>validateProjectTaskResult(invalid,closed,terminal));
  const after={...setup,revision:16};
  // Closed history can allow a fresh task only under native actor's run-idle policy, not generic profile setup.
  assert.deepEqual(validateProjectTaskSetup(after,closed),after);
});
test("C5 durable local/result/disclosure observations are not completion; local cancel exact",async()=>{
  const active={...s,revision:13,runs:[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"}],capabilities:{...s.capabilities,projectTaskMutationBlocked:true,projectTaskSetupAllowed:false,projectTaskRunIdle:false,projectTaskReactivationAllowed:false}};
  const observed={...terminal,revision:13,stage:"local-result-recorded",resultId:null};
  let reply=observed;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.readProjectTaskStatus(active,"20"),observed);
  await assert.rejects(b.readProjectTaskResult(active,observed));assert.equal(calls.length,1);
  reply={status:"local-cancellation-requested",workspaceId:"1",workspaceEpoch:"7",taskId:"5",revision:13};
  assert.deepEqual(await b.cancelProjectTask(active,"5"),reply);
  assert.deepEqual(calls.at(-1),["cancel_project_task",{...scope,expectedRevision:13,taskId:"5"}]);
  reply={...reply,revision:14};await assert.rejects(b.cancelProjectTask(active,"5"));
  reply={status:"stale-no-request",workspaceId:"1",workspaceEpoch:"7",taskId:"5",expectedRevision:13,revision:14};
  assert.deepEqual(await b.cancelProjectTask(active,"5"),reply);
  for(const bad of [{...reply,expectedRevision:12},{...reply,revision:13},{...reply,taskId:"6"},{...reply,cancelled:true}]){
    reply=bad;await assert.rejects(b.cancelProjectTask(active,"5"));
  }

  reply={...observed,stage:"completed",resultId:"21"};await assert.rejects(b.readProjectTaskStatus(active,"20"));
});

test("C5 native task link and exact review receipt cannot be inferred from generic run IDs",async()=>{
  const link={workspaceId:"1",workspaceEpoch:"7",taskId:"5",revision:16,run:terminal};
  let reply=link;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.readProjectTaskLink(closed,"5"),link);
  assert.deepEqual(calls.at(-1),["read_project_task_link",{...scope,expectedRevision:16,taskId:"5"}]);
  for(const bad of [{...link,taskId:"6"},{...link,revision:15},{...link,run:{...terminal,resultId:null}},{...link,grantId:"1"}])
    assert.throws(()=>validateProjectTaskLink(bad,closed,"5"));
  await assert.rejects(b.sendProjectTask(closed,{...setup,revision:16},"5",link));
  const denied={status:"denied",workspaceId:"1",workspaceEpoch:"7",taskId:"5",runId:"20",resultId:"21",revision:16,review:"unreviewed",reviewId:null};
  reply=denied;assert.deepEqual(await b.reviewProjectTaskResult(closed,link,"accept"),denied);
  assert.deepEqual(calls.at(-1),["review_project_task_result",{...scope,expectedRevision:16,taskId:"5",runId:"20",resultId:"21",decision:"accept"}]);
  const accepted={...denied,status:"reviewed",revision:17,review:"accepted",reviewId:"22"};
  reply=accepted;assert.deepEqual(await b.reviewProjectTaskResult(closed,link,"accept"),accepted);
  for(const bad of [{...accepted,revision:16},{...accepted,review:"rejected"},{...accepted,reviewId:null},{...accepted,resultId:"23"},{...accepted,approved:true}]){
    reply=bad;await assert.rejects(b.reviewProjectTaskResult(closed,link,"accept"));
  }
  const reviewed={...closed,revision:17,runs:[{...closed.runs[0],resultState:"accepted"}]};
  const status={...terminal,revision:17,review:"accepted",reviewId:"22"};
  assert.deepEqual(validateProjectTaskStatus(status,reviewed,"20"),status);
  assert.throws(()=>validateProjectTaskStatus({...status,review:"rejected"},reviewed,"20"));
  await assert.rejects(b.reviewProjectTaskResult(reviewed,{...link,revision:17,run:status},"reject"));
});
