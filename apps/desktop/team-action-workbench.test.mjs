import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validateTeamExecution,validatePriorTeamCandidates} from "./bridge.mjs";
const caps={runtime:true,teams:true,transcript:true,workspaces:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamCatalog:true,teamManualLifecycle:true,teamExecutionSetup:true,teamExecutionActions:true};
const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team"}],selectedWorkspaceId:"1",runs:[],capabilities:caps};
const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:8};
const run={id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"};
const row={workspaceId:"1",workspaceEpoch:"7",revision:10,taskId:"5",runId:"20",phase:run.phase,cancelRequested:false,profileId:"10",profileRevision:3,model:"fixture-model",termination:null,result:null};
const running={...s,revision:10,runs:[run]};
const completed={...running,revision:11,runs:[{...run,phase:"closed",resultState:"unreviewed"}]};
const result={...row,revision:11,phase:"closed",result:{id:"21",body:"Actual fixture result",review:"unreviewed"}};
test("team action caps and exact task/run readback reject foreign, stale, malformed or speculative success",async()=>{
  assert.equal(validateSnapshot(s).capabilities.teamExecutionActions,true);
  assert.throws(()=>validateSnapshot({...s,capabilities:{...caps,teamExecutionSetup:false}}));
  assert.throws(()=>validateSnapshot({...s,capabilities:{...caps,teamExecutionActions:"true"}}));
  let reply=null;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  await assert.rejects(b.readTeamExecution({...s,capabilities:{...caps,teamExecutionActions:false}},"5"));assert.equal(calls.length,0);
  assert.equal(await b.readTeamExecution(s,"5"),null);
  assert.deepEqual(calls[0],["read_team_execution",{...scope,taskId:"5"}]);
  assert.deepEqual(validateTeamExecution(row,running,"5"),row);
  assert.deepEqual(validateTeamExecution(result,completed,"5"),result);
  for(const bad of [{...row,revision:9},{...row,workspaceEpoch:"8"},{...row,taskId:"6"},{...row,runId:"22"},{...row,cancelRequested:true},{...row,phase:"closed"},{...row,result:{id:"1",body:"x",review:"unreviewed"}},{...row,token:"not allowed"}])
    assert.throws(()=>validateTeamExecution(bad,running,"5"));
  for(const bad of [{...result,result:null},{...result,termination:"remote-outcome-unknown"},{...result,result:{...result.result,review:"accepted"}},{...result,result:{...result.result,body:"x".repeat(262145)}}])
    assert.throws(()=>validateTeamExecution(bad,completed,"5"));
});
test("send, cancel and review use exactly one scoped call and reject invalid receipts",async()=>{
  let reply={status:"denied",revision:8};const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.sendTeamTask(s,"5",7),reply);
  reply={status:"admitted",revision:10,taskId:"5",runId:"20"};
  assert.deepEqual(await b.sendTeamTask(s,"5",7),reply);
  assert.deepEqual(calls,[["send_team_task",{...scope,taskId:"5",bindingRevision:7}],["send_team_task",{...scope,taskId:"5",bindingRevision:7}]]);
  await assert.rejects(b.sendTeamTask(running,"5",7));assert.equal(calls.length,2);
  reply={...reply,revision:11};await assert.rejects(b.sendTeamTask(s,"5",7));assert.equal(calls.length,3);
  reply={status:"requested",revision:11};assert.deepEqual(await b.cancelTeamTask(running,row),reply);
  assert.deepEqual(calls.at(-1),["cancel_team_task",{...scope,expectedRevision:10,taskId:"5",runId:"20"}]);
  reply={status:"reviewed",revision:12,resultId:"21",accepted:false};assert.deepEqual(await b.reviewTeamResult(completed,result,false),reply);
  assert.deepEqual(calls.at(-1),["review_team_result",{...scope,expectedRevision:11,taskId:"5",runId:"20",resultId:"21",accept:false}]);
  await assert.rejects(b.reviewTeamResult(completed,result,true));
});
test("prior recovery read allowed without activated catalog, exact retained cohort and no replay",async()=>{
  const cold={...running,capabilities:{...caps,runtime:false,teamCatalog:false,teamManualLifecycle:false}};
  const prior={workspaceId:"1",workspaceEpoch:"7",revision:10,candidates:[row]};
  assert.deepEqual(validatePriorTeamCandidates(prior,cold),prior);
  assert.throws(()=>validatePriorTeamCandidates({...prior,candidates:[row,row]},cold));
  assert.throws(()=>validatePriorTeamCandidates(prior,running));
  let reply=prior;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.priorTeamCandidates(cold),prior);
  reply={status:"closed",revision:11,taskId:"5",runId:"20",termination:"remote-outcome-unknown"};
  assert.deepEqual(await b.reconcilePriorTeam(cold,prior,"5"),reply);
  assert.deepEqual(calls.at(-1),["reconcile_prior_team",{...scope,expectedRevision:10,taskId:"5",runId:"20"}]);
  reply={...reply,termination:"not-attempted"};await assert.rejects(b.reconcilePriorTeam(cold,prior,"5"));
});
