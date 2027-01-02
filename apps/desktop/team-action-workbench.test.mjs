import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validateTeamExecution,validatePriorTeamCandidates,waveMutationBlocked,teamRunContinuity} from "./bridge.mjs";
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
  reply={status:"stale",expectedRevision:10};
  assert.deepEqual(await b.cancelTeamTask(running,row),reply);
  for(const bad of [{...reply,expectedRevision:11},{...reply,revision:11},{status:"stale"}]){
    reply=bad;await assert.rejects(b.cancelTeamTask(running,row));
  }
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

test("team wave is explicit, bounded ordered scoped receipt and actual result readback only",async()=>{
  const wave={...s,capabilities:{...caps,teamExecutionWave:true,teamWaveMutationBlocked:false}};
  const tasks=[{taskId:"5",bindingRevision:7},{taskId:"6",bindingRevision:6}];
  const admitted={status:"admitted",workspaceId:"1",workspaceEpoch:"7",revision:12,runs:[{taskId:"5",runId:"20",armRevision:10},{taskId:"6",runId:"22",armRevision:12}]};
  let reply=admitted;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.equal(validateSnapshot(wave).capabilities.teamExecutionWave,true);
  assert.throws(()=>validateSnapshot({...wave,capabilities:{...wave.capabilities,teamExecutionWave:"yes"}}));
  assert.throws(()=>validateSnapshot({...wave,capabilities:{...wave.capabilities,teamExecutionActions:false}}));
  for(const invalid of [[],Array.from({length:7},(_,i)=>({taskId:String(i+1),bindingRevision:1})),[tasks[0],tasks[0]],[{...tasks[0],approved:true}],[{...tasks[0],bindingRevision:9}]]){
    await assert.rejects(b.sendTeamWave(wave,invalid));
  }
  await assert.rejects(b.sendTeamWave(s,tasks));
  await assert.rejects(b.readTeamWave(s,["5"]));
  await assert.rejects(b.readTeamWave(wave,["5","5"]));
  assert.equal(calls.length,0);
  assert.deepEqual(await b.sendTeamWave(wave,tasks),admitted);
  assert.deepEqual(calls[0],["send_team_wave",{...scope,tasks}]);
  for(const bad of [
    {...admitted,revision:11},{...admitted,workspaceEpoch:"8"},
    {...admitted,runs:[admitted.runs[1],admitted.runs[0]]},
    {...admitted,runs:[admitted.runs[0],{...admitted.runs[1],armRevision:11}]},
    {...admitted,runs:[admitted.runs[0],{...admitted.runs[1],runId:"20"}]}
  ]){reply=bad;await assert.rejects(b.sendTeamWave(wave,tasks));}
  reply={status:"denied",revision:8};assert.deepEqual(await b.sendTeamWave(wave,tasks),reply);
  const next={...wave,capabilities:{...wave.capabilities,teamWaveMutationBlocked:true},revision:12,runs:[run,{...run,id:"22"}]};
  const first={...row,revision:12},second={...row,revision:12,taskId:"6",runId:"22"};
  const actual={workspaceId:"1",workspaceEpoch:"7",revision:12,rows:[{taskId:"5",execution:first},{taskId:"6",execution:second}]};
  reply=actual;
  assert.deepEqual(await b.readTeamWave(next,["5","6"]),actual);
  assert.deepEqual(calls.at(-1),["read_team_wave",{...scope,expectedRevision:12,taskIds:["5","6"]}]);
  for(const bad of [{...actual,revision:11},{...actual,rows:[actual.rows[1],actual.rows[0]]},
    {...actual,rows:[actual.rows[0],{taskId:"6",execution:{...second,runId:"20"}}]},
    {...actual,rows:[actual.rows[0],{taskId:"6",execution:{...second,phase:"closed"}}]},
    {...actual,rows:[actual.rows[0],{...actual.rows[1],body:"unexpected"}]}]){reply=bad;await assert.rejects(b.readTeamWave(next,["5","6"]));}
});

test("actor-owned wave status blocks conflicting operations but not exact wave read/cancel",async()=>{
  const wave={...running,capabilities:{...caps,teamExecutionWave:true,teamWaveMutationBlocked:true}};
  assert.equal(validateSnapshot(wave).capabilities.teamWaveMutationBlocked,true);
  assert.equal(waveMutationBlocked(wave),true);
  assert.equal(waveMutationBlocked(running),false); // generic run phase is not evidence
  const missing={...wave,capabilities:{...caps,teamExecutionWave:true}};
  for(const bad of [missing,{...wave,capabilities:{...caps,teamWaveMutationBlocked:true}},
    {...wave,capabilities:{...wave.capabilities,teamWaveMutationBlocked:"true"}}])assert.throws(()=>validateSnapshot(bad));
  const calls=[],b=createBridge({invoke:async(c,p)=>{
    calls.push([c,p]);
    if(c==="read_team_wave")return {workspaceId:"1",workspaceEpoch:"7",revision:10,rows:[{taskId:"5",execution:row}]};
    if(c==="cancel_team_task")return {status:"requested",revision:11};
    throw Error("unexpected invocation");
  }});
  await assert.rejects(b.createWorkspace(wave,"Another"));
  await assert.rejects(b.createWorkspaceForChat(wave,"Another"));
  await assert.rejects(b.selectWorkspace({...wave,workspaces:[...wave.workspaces,{id:"2",workspaceEpoch:"8",title:"Other"}]},"2"));
  await assert.rejects(b.appendUserMessage(wave,"fixture"));
  await assert.rejects(b.queue(wave));
  await assert.rejects(b.providerProfiles(wave));
  await assert.rejects(b.enableModelRuntime(wave));
  await assert.rejects(b.createProviderProfile(null,"https://example.test/v1/chat/completions","fixture-model","anonymous",null,undefined,wave));
  await assert.rejects(b.activateProviderProfile(null,"10",3,null,wave));
  assert.equal(calls.length,0);
  assert.deepEqual((await b.readTeamWave(wave,["5"])).rows,[{taskId:"5",execution:row}]);
  assert.deepEqual(await b.cancelTeamTask(wave,row),{status:"requested",revision:11});
  assert.deepEqual(calls.map(([c])=>c),["read_team_wave","cancel_team_task"]);
});

test("six exact wave rows include one closed cancel and five immutable actual terminal bodies",async()=>{
  const waveCaps={...caps,teamExecutionWave:true,teamWaveMutationBlocked:false};
  const tasks=Array.from({length:6},(_,i)=>String(i+5));
  const runs=tasks.map((task,i)=>({id:String(20+i),workspaceId:"1",workspaceEpoch:"7",phase:"closed",cancelRequested:i===1,resultState:i===1?"none":i===0?"accepted":i===2?"rejected":"unreviewed"}));
  const snap={...s,revision:30,capabilities:waveCaps,runs};
  const rows=tasks.map((taskId,i)=>({taskId,execution:{workspaceId:"1",workspaceEpoch:"7",revision:30,taskId,runId:runs[i].id,phase:"closed",
    cancelRequested:runs[i].cancelRequested,profileId:"10",profileRevision:3,model:"fixture-model",termination:i===1?"remote-outcome-unknown":null,
    result:i===1?null:{id:String(100+i),body:"Actual fixture result "+taskId,review:runs[i].resultState}}}));
  let reply={workspaceId:"1",workspaceEpoch:"7",revision:30,rows};
  const b=createBridge({invoke:async()=>reply});
  assert.deepEqual(await b.readTeamWave(snap,tasks),reply);
  for(const bad of [{...reply,revision:29},{...reply,workspaceEpoch:"8"},{...reply,rows:rows.slice(0,5)},{...reply,rows:[...rows.slice(0,5),{...rows[5],execution:{...rows[5].execution,result:{...rows[5].execution.result,review:"accepted"}}}]}]){
    reply=bad;await assert.rejects(b.readTeamWave(snap,tasks));
  }
  const previous=rows[3].execution,next={...previous,revision:31};
  assert.equal(teamRunContinuity(previous,next),true);
  assert.equal(teamRunContinuity(previous,{...next,result:{...next.result,review:"accepted"}}),true);
  for(const bad of [{...next,runId:"26"},{...next,profileRevision:4},{...next,phase:"queued"},{...next,result:null},
    {...next,result:{...next.result,id:"999"}},{...next,result:{...next.result,body:"Different valid body"}},
    {...previous,result:{...previous.result,review:"accepted"}}])
    assert.equal(teamRunContinuity(previous,bad),false);
  assert.equal(teamRunContinuity(rows[0].execution,{...rows[0].execution,revision:31,result:{...rows[0].execution.result,review:"rejected"}}),false);
  assert.equal(teamRunContinuity(rows[1].execution,{...rows[1].execution,revision:31,cancelRequested:false}),false);
});
