import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateProviderProfiles} from "./bridge.mjs";
const s={schema:1,revision:16,workspaces:[{id:"1",workspaceEpoch:"7",title:"C5"}],selectedWorkspaceId:"1",runs:[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"closed",cancelRequested:false,resultState:"accepted"}],capabilities:{
  runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,modelProfileLifecycle:true,
  teamSetup:true,teamCatalog:true,teamManualLifecycle:true,teamExecutionSetup:true,teamExecutionActions:true,projectReadOnly:true,
  storageCompatibleV7ProjectInitial:true,projectTaskExecution:true,projectTaskMutationBlocked:false,projectTaskSetupAllowed:false,projectTaskRunIdle:true,projectTaskReactivationAllowed:true}};
const row=(id,revision,eligible,state="enabled")=>({id,revision,model:"fixture-model",mode:"anonymous",state,credentialStatus:"missing",transport:"local-loopback-anonymous",projectReactivationEligible:eligible});
const p={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:4,profiles:[row("10",4,true),row("11",2,false),row("12",2,false,"disabled")],activeProfileId:null,activeProfileRevision:null};
test("closed C5 provider snapshots require authoritative eligibility on every row; ordinary mode rejects extra field",async()=>{
  assert.deepEqual(validateProviderProfiles(p,true,true,true),p);
  assert.throws(()=>validateProviderProfiles(p,true,true,false));
  const missing={...p,profiles:p.profiles.map(({projectReactivationEligible,...r})=>r)};
  assert.throws(()=>validateProviderProfiles(missing,true,true,true));
  assert.throws(()=>validateProviderProfiles({...p,profiles:[...p.profiles.slice(0,2),row("12",2,true,"disabled")]},true,true,true));
  assert.throws(()=>validateProviderProfiles({...p,profiles:[{...p.profiles[0],projectReactivationEligible:"yes"}]},true,true,true));
  let reply=p;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.providerProfiles(s),p);
  reply={status:"activated",catalogRevision:5,profileId:"10",profileRevision:5};
  await assert.rejects(b.activateProviderProfile(p,"11",2,null,s));
  await assert.rejects(b.createProviderProfile(p,"http://127.0.0.1:4446/v1/chat/completions","fixture-model","anonymous",null,"local-loopback-anonymous",s));
  await assert.rejects(b.setProviderProfileState(s,p,"10",4,"disabled"));
  assert.equal(calls.length,1);
  assert.deepEqual(await b.activateProviderProfile(p,"10",4,null,s),reply);
  assert.deepEqual(calls.at(-1),["activate_provider_profile",{expectedCatalogRevision:4,profileId:"10",profileRevision:4,credential:null,transport:"local-loopback-anonymous"}]);
});
test("closed C5 rebind only the identical configured member/profile/model to newer actual active generation",async()=>{
  const scope={workspaceId:"1",workspaceEpoch:"7"},setup={revision:16,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:true,teamExecution:false};
  const catalog={...scope,revision:16,members:[{id:"4",kind:"agent-seat",name:"Bound",roleLabel:"Plan",configRevision:3},{id:"6",kind:"agent-seat",name:"Unbound",roleLabel:"Plan",configRevision:5}],tasks:[]};
  const prior={...scope,memberId:"4",memberRevision:3,bindingRevision:7,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
  const bindings={...scope,revision:16,bindings:[prior],teamExecution:false};
  const active={...p,profiles:[{...p.profiles[0],credentialStatus:"anonymous"},...p.profiles.slice(1)],activeProfileId:"10",activeProfileRevision:4};
  let reply={status:"bound",revision:17,binding:{...prior,bindingRevision:17,providerCatalogRevision:4,profileRevision:4},teamExecution:false};
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  await assert.rejects(b.bindTeamMemberProfile(s,setup,catalog,bindings,active,"6","10"));
  await assert.rejects(b.bindTeamMemberProfile(s,setup,catalog,bindings,active,"4","11"));
  await assert.rejects(b.bindTeamMemberProfile(s,setup,catalog,{...bindings,bindings:[{...prior,profileRevision:4}]},active,"4","10"));
  assert.equal(calls.length,0);
  assert.deepEqual(await b.bindTeamMemberProfile(s,setup,catalog,bindings,active,"4","10"),reply);
  assert.deepEqual(calls.at(-1),["bind_team_member_profile",{...scope,expectedRevision:16,memberId:"4",memberRevision:3,expectedBindingRevision:7,expectedProviderCatalogRevision:4,profileId:"10",profileRevision:4}]);
});
test("C5 volatile runtime enable requires actual current team and execution setup, not capability flags",async()=>{
  const cold={...s,capabilities:{...s.capabilities,runtime:false}};
  const setup={revision:16,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:false,teamExecution:false};
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return {status:"enabled",revision:16,transcriptBody:true}}});
  await assert.rejects(b.enableModelRuntime(cold));
  await assert.rejects(b.enableModelRuntime(cold,{...setup,executionSetupEnabled:false}));
  await assert.rejects(b.enableModelRuntime(cold,{...setup,revision:15}));
  assert.equal(calls.length,0);
  assert.deepEqual(await b.enableModelRuntime(cold,setup),{status:"enabled",revision:16,transcriptBody:true});
  assert.deepEqual(calls,[["enable_model_runtime",{expectedRevision:16}]]);
});
