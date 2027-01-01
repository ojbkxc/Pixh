import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validateTeamExecutionSetup,validateTeamMemberProfiles,teamMemberBindingReadback} from "./bridge.mjs";
const caps={runtime:true,teams:true,transcript:true,workspaces:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamCatalog:true,teamManualLifecycle:true,teamExecutionSetup:true};
const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team"}],selectedWorkspaceId:"1",runs:[],capabilities:caps};
const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:8};
const setup={revision:8,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:true,teamExecution:false};
const catalog={workspaceId:"1",workspaceEpoch:"7",revision:8,members:[
  {id:"4",kind:"agent-seat",configRevision:3,name:"Planner",roleLabel:"Plan"},
  {id:"5",kind:"human",configRevision:4,name:"Reviewer",roleLabel:"Review"}],tasks:[]};
const known={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"missing"}],activeProfileId:null,activeProfileRevision:null};
const prior={workspaceId:"1",workspaceEpoch:"7",revision:8,bindings:[],teamExecution:false};
const binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:9,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
const receipt={status:"bound",revision:9,binding,teamExecution:false};
test("execution setup has explicit compiled capability, exact native state and never execution authority",async()=>{
  assert.equal(validateSnapshot(s).capabilities.teamExecutionSetup,true);
  for(const invalid of [{...caps,teamExecutionSetup:"true"},{...caps,teamSetup:false},{...caps,modelDisconnect:false}])assert.throws(()=>validateSnapshot({...s,capabilities:invalid}));
  const calls=[];let response=setup;const bridge=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  await assert.rejects(bridge.teamExecutionSetup({...s,capabilities:{...caps,teamExecutionSetup:false}}));assert.deepEqual(calls,[]);
  assert.deepEqual(await bridge.teamExecutionSetup(s),setup);
  for(const bad of [{...setup,teamExecution:true},{...setup,executionStorage:false},{...setup,revision:9},{...setup,credential:"never"}]){
    response=bad;await assert.rejects(bridge.teamExecutionSetup(s));
  }
  const before={...s,capabilities:{...caps,runtime:false}},pending={...setup,runtimeEnabled:false,executionStorage:false,executionSetupEnabled:false};
  response={status:"denied",revision:8,executionStorage:false};
  assert.deepEqual(await bridge.enableTeamExecutionSetup(before,pending),response);
  response={status:"enabled",revision:8,executionStorage:true,executionSetupEnabled:true,teamExecution:false};
  assert.deepEqual(await bridge.enableTeamExecutionSetup(before,pending),response);
  assert.deepEqual(calls.slice(-2),[["enable_team_execution_setup",{expectedRevision:8}],["enable_team_execution_setup",{expectedRevision:8}]]);
  const n=calls.length;await assert.rejects(bridge.enableTeamExecutionSetup(s,setup));assert.equal(calls.length,n);
});
test("member binding validates actual AgentSeat and enabled model metadata, exact revision fence and no credential payload",async()=>{
  const calls=[];let response=prior;const bridge=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  assert.deepEqual(await bridge.readTeamMemberProfiles(s,setup),prior);
  assert.deepEqual(calls,[["read_team_member_profiles",scope]]);
  const n=calls.length;
  for(const args of [[s,setup,catalog,prior,known,"5","10"],[s,setup,catalog,prior,known,"4","999"],
    [s,setup,catalog,prior,{...known,sessionUncertain:true},"4","10"],[s,setup,catalog,prior,{...known,profiles:[{...known.profiles[0],state:"disabled"}]},"4","10"],
    [{...s,runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"queued",cancelRequested:false,resultState:"none"}]},setup,catalog,prior,known,"4","10"]])await assert.rejects(bridge.bindTeamMemberProfile(...args));
  assert.equal(calls.length,n);
  response=receipt;assert.deepEqual(await bridge.bindTeamMemberProfile(s,setup,catalog,prior,known,"4","10"),receipt);
  assert.deepEqual(calls.at(-1),["bind_team_member_profile",{...scope,memberId:"4",memberRevision:3,expectedBindingRevision:null,expectedProviderCatalogRevision:3,profileId:"10",profileRevision:3}]);
  for(const bad of [{...receipt,teamExecution:true},{...receipt,revision:10},{...receipt,binding:{...binding,memberId:"5"}},{...receipt,binding:{...binding,profileRevision:4}},{...receipt,binding:{...binding,model:"other"}},{...receipt,binding:{...binding,requiresRevalidation:false}}]){
    response=bad;await assert.rejects(bridge.bindTeamMemberProfile(s,setup,catalog,prior,known,"4","10"));
  }
  response={status:"denied",revision:8};assert.deepEqual(await bridge.bindTeamMemberProfile(s,setup,catalog,prior,known,"4","10"),response);
});
test("binding readback accepts only exact receipt and all unaffected peer rows, never future authority",()=>{
  const after={...prior,revision:9,bindings:[binding]};
  assert.deepEqual(validateTeamMemberProfiles(after,scope,9),after);
  assert.ok(teamMemberBindingReadback(prior,after,receipt));
  const denial={status:"denied",revision:8};assert.ok(teamMemberBindingReadback(prior,prior,denial));
  for(const wrong of [{...after,teamExecution:true},{...after,revision:10},{...after,bindings:[{...binding,profileRevision:4}]},{...after,bindings:[]}])assert.equal(teamMemberBindingReadback(prior,wrong,receipt),false);
  const peer={...binding,memberId:"6",bindingRevision:7};const before={...prior,bindings:[peer]};
  assert.equal(teamMemberBindingReadback(before,after,receipt),false);
  assert.ok(teamMemberBindingReadback(before,{...after,bindings:[binding,peer]},receipt));
  for(const wrong of [{...after,bindings:[binding,binding]},{...after,bindings:[{...binding,workspaceEpoch:"8"}]},{...after,bindings:[{...binding,requiresRevalidation:false}]}])assert.throws(()=>validateTeamMemberProfiles(wrong,scope,9));
});
