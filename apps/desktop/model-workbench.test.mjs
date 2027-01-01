import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import vm from "node:vm";
import {createBridge,validateSnapshot,validateProviderProfiles,activeModelProfile,validateTranscriptPage,validateModelStatus,validatePriorModelRecovery,transcriptScope,transcriptText,transcriptTextBytes,workspaceTitle,workspaceManagementAllowed} from "./bridge.mjs";

const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:2};
const snapshot={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Desk"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:true,teams:false,transcript:true,modelSetup:true}};
const profile={id:"10",revision:3,model:"fixture-model",mode:"bearer-required",state:"enabled",credentialStatus:"ready"};
const ready={runtimeEnabled:true,transcriptBody:true,catalogRevision:3,profiles:[profile],activeProfileId:"10",activeProfileRevision:3};
const disabled={runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
const enabledEmpty={...ready,catalogRevision:0,profiles:[],activeProfileId:null,activeProfileRevision:null};
const user={id:"3",revision:3,role:"user",replyTo:null,text:"Synthetic user"};
const longBody="🙂".repeat(1000);
const assistant={id:"5",revision:5,role:"assistant",replyTo:"3",text:longBody};
const status={workspaceId:"1",workspaceEpoch:"7",userMessageId:"3",runId:"1",revision:4,phase:"dispatch-uncertain",cancelRequested:false,termination:null,resultMessageId:null,profileId:"10",profileRevision:3};
const snap=revision=>({...snapshot,revision});
const stopped=revision=>({...snap(revision),capabilities:{...snapshot.capabilities,runtime:false}});

test("native model metadata is exact, no secret or endpoint readback, legacy capability refuses",async()=>{
  assert.deepEqual(validateProviderProfiles(disabled),disabled);
  assert.deepEqual(validateProviderProfiles({...disabled,transcriptBody:true}),{...disabled,transcriptBody:true});
  assert.deepEqual(activeModelProfile(validateProviderProfiles(ready)),profile);
  for(const bad of [{...ready,endpoint:"https://unused.invalid"},{...ready,profiles:[{...profile,credential:"never"}]},{...ready,profiles:[profile,profile]},{...ready,activeProfileRevision:2},{...disabled,catalogRevision:0}])assert.throws(()=>validateProviderProfiles(bad));
  assert.throws(()=>validateProviderProfiles({...ready,profiles:[{...profile,credentialStatus:"missing"}]}));
  const inactive={...ready,activeProfileId:null,activeProfileRevision:null,profiles:[{...profile,credentialStatus:"missing"}]};
  assert.equal(activeModelProfile(validateProviderProfiles(inactive)),null);
  const calls=[];const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return ready}});
  const legacy={...snapshot,capabilities:{runtime:false,teams:true,transcript:true}};
  await assert.rejects(b.providerProfiles(legacy));assert.equal(calls.length,0);
  assert.deepEqual(await b.providerProfiles(snapshot),ready);
  assert.deepEqual(calls,[["get_provider_profiles",{}]]);
  assert.throws(()=>validateSnapshot({...snapshot,capabilities:{...snapshot.capabilities,modelSetup:"true"}}));
});

test("provider setup and activation invoke exact bounded scope once, no secret echoed",async()=>{
  const calls=[],credential="synthetic-not-a-real-key",endpoint="https://example.invalid/v1/chat/completions";
  let reply={status:"activated",catalogRevision:3,profileId:"10",profileRevision:3};
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.createProviderProfile(enabledEmpty,endpoint,"fixture-model","bearer-required",credential),reply);
  assert.deepEqual(calls,[["create_provider_profile",{expectedCatalogRevision:0,endpoint,model:"fixture-model",mode:"bearer-required",credential}]]);
  for(const url of ["http://example.invalid/v1/chat/completions","https://user@example.invalid/v1/chat/completions","https://example.invalid/v1/chat/completions?key=x","https://example.invalid/","https://example.invalid/v1/chat/completions#"]){
    await assert.rejects(b.createProviderProfile(enabledEmpty,url,"fixture-model","bearer-required",credential));
  }
  assert.equal(calls.length,1);
  reply={status:"activated",catalogRevision:4,profileId:"10",profileRevision:4};
  assert.deepEqual(await b.activateProviderProfile(ready,"10",3,credential),reply);
  assert.deepEqual(calls[1],["activate_provider_profile",{expectedCatalogRevision:3,profileId:"10",profileRevision:3,credential}]);
  reply={...reply,credential};await assert.rejects(b.activateProviderProfile(ready,"10",3,credential));
  let attempts=0;const unknown=createBridge({invoke:async()=>{attempts++;throw Error("unknown")}});
  await assert.rejects(unknown.createProviderProfile(enabledEmpty,endpoint,"fixture-model","bearer-required",credential));assert.equal(attempts,1);
});

test("enable/send/status/cancel are exact scoped native commands with no retransmission",async()=>{
  const calls=[];let reply={status:"enabled",revision:2,transcriptBody:true};
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.enableModelRuntime({...snapshot,capabilities:{...snapshot.capabilities,runtime:false}}),reply);
  assert.deepEqual(calls[0],["enable_model_runtime",{expectedRevision:2}]);
  const denied={status:"denied",revision:2,transcriptBody:true};
  const d=createBridge({invoke:async()=>denied});
  assert.deepEqual(await d.enableModelRuntime(stopped(2)),denied);
  await assert.rejects(createBridge({invoke:async()=>({...denied,revision:3})}).enableModelRuntime(stopped(2)));
  reply={status:"admitted",runId:"1",userMessageId:"3",revision:4};
  assert.deepEqual(await b.sendModelMessage(snap(3),"3",ready),reply);
  assert.deepEqual(calls[1],["send_model_message",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:3,userMessageId:"3",profileId:"10",profileRevision:3}]);
  reply=status;assert.deepEqual(await b.readModelRunStatus(snap(4),"3"),status);
  assert.deepEqual(calls[2],["read_model_run_status",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:4,userMessageId:"3"}]);
  reply={status:"requested",revision:5};assert.deepEqual(await b.cancelModelRun(snap(4),status),reply);
  assert.deepEqual(calls[3],["cancel_model_run",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:4,runId:"1"}]);
  await assert.rejects(b.cancelModelRun(snap(4),{...status,cancelRequested:true}));assert.equal(calls.length,4);
  for(const bad of [{...status,workspaceEpoch:"8"},{...status,revision:3},{...status,phase:"closed"},{...status,resultMessageId:"5"}])assert.throws(()=>validateModelStatus(bad,snap(4),"3"));
  assert.deepEqual(validateModelStatus({...status,revision:5,phase:"closed",resultMessageId:"5"},snap(5),"3"),{...status,revision:5,phase:"closed",resultMessageId:"5"});
  assert.deepEqual(validateModelStatus({...status,revision:6,phase:"closed",cancelRequested:true,termination:"remote-outcome-unknown"},snap(6),"3"),{...status,revision:6,phase:"closed",cancelRequested:true,termination:"remote-outcome-unknown"});
  let attempts=0;const unknown=createBridge({invoke:async()=>{attempts++;throw Error("lost ack")}});
  await assert.rejects(unknown.sendModelMessage(snap(3),"3",ready));assert.equal(attempts,1);
});

test("body-v3 accepts exact long replies and byte-budget short pages without weakening v2",()=>{
  const page={workspaceId:"1",workspaceEpoch:"7",revision:5,entries:[user,assistant],nextAfterRevision:null};
  assert.throws(()=>validateTranscriptPage(page,snap(5),0,100));
  assert.deepEqual(validateTranscriptPage(page,snap(5),0,100,[],true),page);
  const entries=[];for(let i=0;i<3;i++){
    const id=String(i*2+1),revision=i*2+1;
    entries.push({id,revision,role:"user",replyTo:null,text:"u"},
      {id:String(revision+1),revision:revision+1,role:"assistant",replyTo:id,text:"x".repeat(256*1024)});
  }
  const budgetPage={workspaceId:"1",workspaceEpoch:"7",revision:8,entries,nextAfterRevision:6};
  assert.deepEqual(validateTranscriptPage(budgetPage,snap(8),0,100,[],true),budgetPage);
  assert.throws(()=>validateTranscriptPage({...page,nextAfterRevision:5},snap(5),0,100,[],true));
  assert.throws(()=>validateTranscriptPage({...budgetPage,nextAfterRevision:5},snap(8),0,100,[],true));
  const oversized={...page,entries:[user,{...assistant,text:"x".repeat(256*1024+1)}]};
  assert.throws(()=>validateTranscriptPage(oversized,snap(5),0,100,[],true));
});


const app=readFileSync(new URL("./app.mjs",import.meta.url),"utf8");
function section(start,end){
  const a=app.indexOf(start),b=app.indexOf(end,a);
  assert.ok(a>=0&&b>a,"real workbench source");
  return app.slice(a,b);
}
function fakeNodes(){
  const nodes=new Map();
  function make(){
    return {value:"",textContent:"",hidden:false,disabled:false,style:{},dataset:{},children:[],
      append(...items){this.children.push(...items)},
      replaceChildren(){this.children=[]},
      setAttribute(){},removeAttribute(){},contains(){return false},focus(){},click(){return this.onclick?.()}};
  }
  return {make,get(id){if(!nodes.has(id))nodes.set(id,make());return nodes.get(id)}};
}
function modelWorkbench(scenario){
  const restarted=scenario.startsWith("restart"),runtimeSnapshot=restarted?stopped:snap,metadata=restarted?{...disabled,transcriptBody:true}:ready;
  let revision=restarted?4:2,rows=restarted?[user]:[],run=restarted?status:null,appendCount=0,sendCount=0,cancelCount=0;
  const calls=[],nodes=fakeNodes(),notices=[];
  const bridge=createBridge({invoke:async(command,payload)=>{
    calls.push([command,payload]);
    if(command==="get_snapshot")return runtimeSnapshot(revision);
    if(command==="get_provider_profiles")return metadata;
    if(command==="read_transcript"){
      assert.equal(payload.expectedRevision,revision);
      const entries=rows.filter(e=>e.revision>payload.afterRevision).slice(0,payload.limit);
      return {workspaceId:"1",workspaceEpoch:"7",revision,entries,nextAfterRevision:null};
    }
    if(command==="append_user_message"){
      assert.equal(payload.expectedRevision,revision);
      appendCount++;revision++;
      const message={id:String(revision),revision,role:"user",replyTo:null,text:payload.text};
      rows.push(message);return {workspaceId:"1",workspaceEpoch:"7",messageId:message.id,revision};
    }
    if(command==="send_model_message"){
      assert.equal(payload.expectedRevision,revision);assert.equal(payload.userMessageId,rows.at(-1).id);
      assert.equal(payload.profileId,"10");assert.equal(payload.profileRevision,3);
      assert.equal("text" in payload,false);sendCount++;
      if(scenario==="unknown")throw Error("synthetic lost admission ACK");
      if(scenario==="denied")return {status:"denied"};
      revision++;run={...status,revision};return {status:"admitted",runId:"1",userMessageId:"3",revision};
    }
    if(command==="read_model_run_status"){
      assert.equal(payload.expectedRevision,revision);assert.equal(payload.userMessageId,"3");
      if(scenario==="restart-unavailable")throw Error("synthetic unavailable readback");
      return run?{...run,revision}:null;
    }
    if(command==="cancel_model_run"){
      assert.equal(payload.runId,"1");assert.equal(payload.expectedRevision,revision);
      cancelCount++;revision++;run={...run,cancelRequested:true,revision};return {status:"requested",revision};
    }
    throw Error("unexpected command");
  }});
  const scope={snapshot:runtimeSnapshot(revision),providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,view:"native-chat",
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),appendMessageMeta(){},
    activeModelProfile,transcriptScope,transcriptText,transcriptTextBytes,
    document:{activeElement:null,body:{}},setTimeout:()=>1,clearTimeout(){},
    notify:message=>notices.push(message),
    async readProviders(s){scope.providers=await bridge.providerProfiles(s);return scope.providers}
  };
  vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+
    section("function createTranscriptView(){","/** Separate durable catalog UI.")+
    "\nconst fixtureView=createTranscriptView();function renderNative(){fixtureView.update()}renderNative();",scope);
  return {nodes,calls,scope,counts:()=>[appendCount,sendCount,cancelCount],
    async draftAndSend(){await nodes.get("transcript-refresh").onclick();nodes.get("transcript-input").value="Synthetic user";nodes.get("transcript-input").oninput();await nodes.get("model-send").onclick()},
    finish(){revision++;rows.push({id:String(revision),revision,role:"assistant",replyTo:"3",text:longBody});run={...run,revision,phase:"closed",resultMessageId:String(revision)}},
    finishCancelled(){revision++;run={...run,revision,phase:"closed",termination:"remote-outcome-unknown",resultMessageId:null}}
  };
}
test("actual workbench sends one saved user ID and renders only verified long assistant readback",async()=>{
  const w=modelWorkbench("success");
  await w.draftAndSend();
  assert.deepEqual(w.counts(),[1,1,0]);
  assert.equal(w.nodes.get("transcript-input").value,"");
  assert.equal(w.nodes.get("model-send").disabled,true);
  w.finish();
  await w.nodes.get("model-check").onclick();
  assert.equal(w.nodes.get("model-status").textContent,"已核验原生模型回复。");
  assert.ok(w.nodes.get("transcript-entries").children.some(row=>row.textContent===longBody));
  assert.deepEqual(w.counts(),[1,1,0]);
});
test("actual workbench cancel is one durable latch, unknown result is not a fabricated reply",async()=>{
  const w=modelWorkbench("cancel");
  await w.draftAndSend();await w.nodes.get("model-check").onclick();
  assert.equal(w.nodes.get("model-cancel").hidden,false);
  await w.nodes.get("model-cancel").onclick();
  assert.deepEqual(w.counts(),[1,1,1]);
  w.finishCancelled();await w.nodes.get("model-check").onclick();
  assert.match(w.nodes.get("model-status").textContent,/远端结果不确定/);
  assert.equal(w.nodes.get("transcript-entries").children.length,1);
  assert.deepEqual(w.counts(),[1,1,1]);
});
test("lost model admission ack and denial never resend the already saved user record",async()=>{
  for(const scenario of ["unknown","denied"]){
    const w=modelWorkbench(scenario);
    await w.draftAndSend();assert.deepEqual(w.counts(),[1,1,0]);
    assert.equal(w.nodes.get("transcript-input").value,"");
    if(scenario==="unknown"){
      await w.nodes.get("model-check").onclick();
      assert.match(w.nodes.get("model-status").textContent,/未确认/);
    }else assert.match(w.nodes.get("model-status").textContent,/未批准发送/);
    await w.nodes.get("model-send").onclick();
    assert.deepEqual(w.counts(),[1,1,0]);
    assert.equal(w.nodes.get("transcript-entries").children.length,1);
  }
});
test("actual provider form clears transient credential before native call and validates readback",async()=>{
  const nodes=fakeNodes(),secret="synthetic-not-a-real-key";let profileState=enabledEmpty,setupCalls=0;
  const bridge=createBridge({invoke:async(command,payload)=>{
    if(command==="get_snapshot")return snapshot;
    if(command==="get_provider_profiles")return profileState;
    if(command==="create_provider_profile"){
      setupCalls++;assert.equal(nodes.get("provider-key").value,"");
      assert.equal(payload.credential,secret);
      profileState=ready;return {status:"activated",catalogRevision:3,profileId:"10",profileRevision:3};
    }
    throw Error("unexpected command");
  }});
  const scope={snapshot,providers:enabledEmpty,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,transcriptView:null,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(s=scope.snapshot){scope.providers=await bridge.providerProfiles(s);return scope.providers}};
  vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+
    section("function createProviderView(){","/** Authoritative native records;")+
    "\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  nodes.get("provider-endpoint").value="https://example.invalid/v1/chat/completions";
  nodes.get("provider-model").value="fixture-model";nodes.get("provider-mode").value="bearer-required";nodes.get("provider-key").value=secret;
  await nodes.get("provider-create").onsubmit({preventDefault(){}});
  assert.equal(setupCalls,1);assert.equal(nodes.get("provider-key").value,"");
  assert.equal(nodes.get("provider-endpoint").value,"");
  assert.equal(activeModelProfile(scope.providers).id,"10");
  assert.match(nodes.get("provider-status").textContent,/模型配置已启用/);
});

test("model-capable startup opens genuine workspace chat only when untouched; legacy remains unchanged",async()=>{
  for(const [cap,draft,touched,expected] of [[true,"",false,true],[false,"",false,false],[true,"unfinished",false,false],[true,"",true,false]]){
    const nodes=fakeNodes(),opens=[];nodes.get("prompt").value=draft;
    const current={...snapshot,capabilities:{...snapshot.capabilities,modelSetup:cap}};
    const scope={snapshot:null,view:"chat",viewTouched:touched,$:id=>nodes.get(id),
      bridge:{snapshot:async()=>current},async nativeOperation(work){scope.snapshot=await work()},
      show(next,focus){opens.push([next,focus]);scope.view=next},
      transcriptView:{async refresh(){opens.push("read-only-refresh")}}};
    vm.createContext(scope);
    vm.runInContext(section("async function refreshNative(","/** Actual native provider configuration."),scope);
    await vm.runInContext("refreshNative(true)",scope);
    if(expected)assert.deepEqual(opens,[["native-chat",false],"read-only-refresh"]);
    else assert.deepEqual(opens,[]);
  }
});

test("v3 restart reads durable model status without enabled runtime, blocks resend and cancel",async()=>{
  const s=stopped(4),calls=[];
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return status}});
  assert.deepEqual(await b.readModelRunStatus(s,"3"),status);
  assert.deepEqual(calls,[["read_model_run_status",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:4,userMessageId:"3"}]]);
  await assert.rejects(b.sendModelMessage(s,"3",ready));await assert.rejects(b.cancelModelRun(s,status));
  assert.equal(calls.length,1);
  const w=modelWorkbench("restart");await w.nodes.get("transcript-refresh").onclick();
  assert.match(w.nodes.get("model-status").textContent,/远端结果不确定/);
  assert.equal(w.nodes.get("model-cancel").hidden,true);assert.equal(w.nodes.get("transcript-input").disabled,true);
  assert.equal(w.nodes.get("model-send").disabled,true);assert.deepEqual(w.counts(),[0,0,0]);
  w.finishCancelled();await w.nodes.get("model-check").onclick();
  assert.match(w.nodes.get("model-status").textContent,/本地模型任务已结束/);
  assert.equal(w.nodes.get("transcript-input").disabled,false);assert.deepEqual(w.counts(),[0,0,0]);
  const unread=modelWorkbench("restart-unavailable");await unread.nodes.get("transcript-refresh").onclick();
  assert.match(unread.nodes.get("model-status").textContent,/历史模型状态尚未核验/);
  assert.equal(unread.nodes.get("transcript-input").disabled,true);assert.deepEqual(unread.counts(),[0,0,0]);
});
test("actual runtime enable denial preserves pre-state, remains an explicit choice",async()=>{
  for(const transcriptBody of [false,true]){
    const nodes=fakeNodes(),s=stopped(2),metadata={...disabled,transcriptBody};let attempts=0;
    const bridge=createBridge({invoke:async(c)=>{
      if(c==="get_snapshot")return s;
      if(c==="get_provider_profiles")return metadata;
      if(c==="enable_model_runtime"){attempts++;return {status:"denied",revision:2,transcriptBody}}
      throw Error("unexpected command");
    }});
    const scope={snapshot:s,providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,transcriptView:null,
      $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
      async readProviders(next=scope.snapshot){scope.providers=await bridge.providerProfiles(next);return scope.providers}};
    vm.createContext(scope);
    vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createProviderView(){","/** Authoritative native records;")+"\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
    await nodes.get("provider-enable").onclick();
    assert.equal(attempts,1);assert.equal(scope.bridgeUncertain,false);assert.equal(scope.providers.runtimeEnabled,false);
    assert.equal(nodes.get("provider-enable").disabled,false);assert.match(nodes.get("provider-status").textContent,/未批准启用/);
  }
});

const recoveryCandidate={runId:"1",userMessageId:"3",profileId:"10",profileRevision:3,cancelRequested:false};
const recoverableRun={id:"1",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"};
const recoverySnap=(revision=5,closed=false,other=false)=>({...stopped(revision),capabilities:{...stopped(revision).capabilities,modelRecovery:true},
  runs:[{...recoverableRun,phase:closed?"closed":"dispatch-uncertain"},...(other?[{...recoverableRun,id:"2",workspaceId:"2",workspaceEpoch:"8",phase:"queued"}]:[])],
  workspaces:[...snapshot.workspaces,...(other?[{id:"2",workspaceEpoch:"8",title:"Other"}]:[])]});
const recoveryList=(revision=5,closed=false)=>({workspaceId:"1",workspaceEpoch:"7",revision,candidates:closed?[]:[recoveryCandidate]});
test("prior recovery bridge admits only exact selected prior run and no new command for legacy or live runtime",async()=>{
  const s=recoverySnap(),known=recoveryList(),calls=[];
  let reply=known;
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.priorModelRecoveryCandidates(s),known);
  assert.deepEqual(calls,[["prior_model_recovery_candidates",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:5}]]);
  for(const bad of [{...known,revision:4},{...known,workspaceEpoch:"8"},{...known,candidates:[recoveryCandidate,recoveryCandidate]},
    {...known,candidates:[{...recoveryCandidate,cancelRequested:true}]},{...known,candidates:[{...recoveryCandidate,runId:"2"}]},
    {...known,candidates:[{...recoveryCandidate,credential:"never"}]}])assert.throws(()=>validatePriorModelRecovery(bad,s));
  await assert.rejects(b.priorModelRecoveryCandidates(stopped(5)));await assert.rejects(b.priorModelRecoveryCandidates({...s,capabilities:{...s.capabilities,runtime:true}}));
  await assert.rejects(b.closePriorModelRun(s,known,"1","4"));assert.equal(calls.length,1);
  reply={status:"denied",revision:5};
  assert.deepEqual(await b.closePriorModelRun(s,known,"1","3"),reply);
  assert.deepEqual(calls[1],["close_prior_model_run",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:5,runId:"1",userMessageId:"3"}]);
  reply={status:"closed",revision:6,workspaceId:"1",workspaceEpoch:"7",runId:"1",userMessageId:"3",termination:"remote-outcome-unknown"};
  assert.deepEqual(await b.closePriorModelRun(s,known,"1","3"),reply);
  reply={...reply,termination:"not-attempted"};await assert.rejects(b.closePriorModelRun(s,known,"1","3"));
});
function recoveryWorkbench(scenario,other=false){
  let revision=5,closed=false,attempts=0;const nodes=fakeNodes(),calls=[],rows=[user,{id:"5",revision:5,role:"user",replyTo:null,text:"Later local note"}];
  const metadata={...disabled,transcriptBody:true};
  const bridge=createBridge({invoke:async(command,payload)=>{
    calls.push([command,payload]);
    if(command==="get_snapshot")return recoverySnap(revision,closed,other);
    if(command==="get_provider_profiles")return metadata;
    if(command==="prior_model_recovery_candidates"){assert.equal(payload.expectedRevision,revision);return recoveryList(revision,closed)}
    if(command==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision,entries:rows.filter(r=>r.revision>payload.afterRevision),nextAfterRevision:null};
    if(command==="read_model_run_status"){
      assert.equal(payload.expectedRevision,revision);assert.equal(payload.userMessageId,"3");
      return {...status,revision,cancelRequested:scenario==="wrong-cancel"&&closed,phase:closed?"closed":"dispatch-uncertain",termination:closed?"remote-outcome-unknown":null};
    }
    if(command==="close_prior_model_run"){
      attempts++;assert.equal(payload.runId,"1");assert.equal(payload.userMessageId,"3");assert.equal(payload.expectedRevision,revision);
      if(scenario==="denied")return {status:"denied",revision};
      if(scenario==="unknown")throw Error("lost before commit");
      closed=true;revision++;
      if(scenario==="lost-closed")throw Error("lost after commit");
      return {status:"closed",revision,workspaceId:"1",workspaceEpoch:"7",runId:"1",userMessageId:"3",termination:"remote-outcome-unknown"};
    }
    throw Error("unexpected command "+command);
  }});
  const scope={snapshot:recoverySnap(revision,false,other),providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,view:"native-chat",
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),appendMessageMeta(){},activeModelProfile,transcriptScope,transcriptText,transcriptTextBytes,
    document:{activeElement:null,body:{}},setTimeout:()=>1,clearTimeout(){},notify(){},
    async readProviders(s){scope.providers=await bridge.providerProfiles(s);return scope.providers}};
  vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createTranscriptView(){","/** Separate durable catalog UI.")+"\nconst fixtureView=createTranscriptView();function renderNative(){fixtureView.update()}renderNative();",scope);
  const flatten=n=>[n,...n.children.flatMap(flatten)];
  const contents=()=>flatten(nodes.get("model-recovery"));
  return {scope,calls,nodes,contents,attempts:()=>attempts,refresh:()=>nodes.get("transcript-refresh").onclick(),
    close:()=>contents().find(n=>n.id==="model-recover-1")};
}
test("actual recovery uses earlier durable prior candidate instead of transcript tail; closure readback never resends",async()=>{
  for(const scenario of ["closed","lost-closed"]){
    const w=recoveryWorkbench(scenario,true);await w.refresh();
    assert.ok(w.calls.findIndex(([c])=>c==="prior_model_recovery_candidates")<w.calls.findIndex(([c])=>c==="read_transcript"));
    assert.ok(w.contents().some(n=>n.textContent.includes("消息 #3")));
    assert.ok(w.contents().some(n=>n.textContent.includes("其他工作区")));
    assert.equal(w.nodes.get("model-open-workspaces").hidden,false);
    assert.equal(w.nodes.get("model-cancel").hidden,true);assert.equal(w.nodes.get("transcript-input").disabled,true);
    await w.close().onclick();assert.equal(w.attempts(),1);
    assert.ok(w.contents().some(n=>n.textContent.includes("已结束本地任务")));
    assert.equal(w.close(),undefined);assert.equal(w.scope.bridgeUncertain,false);
    assert.equal(w.nodes.get("transcript-entries").children.length,2);
    assert.equal(w.calls.some(([c])=>["send_model_message","append_user_message","enable_model_runtime","activate_provider_profile"].includes(c)),false);
  }
});
test("prior closure denial preserves action; unknown unconfirmed acknowledgement remains read-only",async()=>{
  for(const scenario of ["denied","unknown","wrong-cancel"]){
    const w=recoveryWorkbench(scenario);await w.refresh();await w.close().onclick();assert.equal(w.attempts(),1);
    if(scenario==="denied"){
      assert.ok(w.contents().some(n=>n.textContent.includes("未确认结束")));assert.equal(w.close().disabled,false);
      assert.equal(w.scope.bridgeUncertain,false);
    }else{
      assert.equal(w.scope.bridgeUncertain,true);await w.refresh();
      assert.ok(w.contents().some(n=>n.textContent.includes("结果尚待核验")));
      assert.equal(w.close(),undefined);assert.equal(w.nodes.get("transcript-input").disabled,true);
    }
    assert.equal(w.attempts(),1);
  }
});

test("global nonclosed task prevents runtime enable despite selected recovery list being empty",async()=>{
  const nodes=fakeNodes(),s=recoverySnap(6,true,true),metadata={...disabled,transcriptBody:true};let attempts=0;
  const bridge=createBridge({invoke:async(c)=>{if(c==="get_snapshot")return s;if(c==="get_provider_profiles")return metadata;if(c==="enable_model_runtime")attempts++;throw Error("unexpected command")}});
  const scope={snapshot:s,providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,transcriptView:null,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(next=scope.snapshot){scope.providers=await bridge.providerProfiles(next);return scope.providers}};
  vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createProviderView(){","/** Authoritative native records;")+"\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  assert.equal(nodes.get("provider-enable").disabled,true);
  assert.match(nodes.get("provider-status").textContent,/仍有未结束/);
  await nodes.get("provider-enable").onclick();assert.equal(attempts,0);
});

const historySnapshot={...snapshot,capabilities:{...snapshot.capabilities,workspaces:true},workspaces:[{id:"1",workspaceEpoch:"7",title:"Same name"}]};
test("native chat create requires a unique exact new scope, not a matching title or later revision",async()=>{
  const s=historySnapshot,good={...s,revision:3,workspaces:[...s.workspaces,{id:"2",workspaceEpoch:"8",title:"Same name"}]};
  let next=good;const calls=[];
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_snapshot"?next:undefined}});
  assert.deepEqual(await b.createWorkspaceForChat(s,"Same name"),{snapshot:good,workspace:good.workspaces[1]});
  assert.deepEqual(calls,[["create_workspace",{title:"Same name",expectedRevision:2}],["get_snapshot",{}]]);
  for(const bad of [{...good,revision:4},{...good,selectedWorkspaceId:"2"},{...good,workspaces:[...good.workspaces,{id:"3",workspaceEpoch:"9",title:"Same name"}]}]){
    next=bad;await assert.rejects(b.createWorkspaceForChat(s,"Same name"));
  }
  const old={...s,capabilities:{...s.capabilities,modelSetup:false}};
  const count=calls.length;await assert.rejects(b.createWorkspaceForChat(old,"Same name"));assert.equal(calls.length,count);
});
function nativeHistoryFixture(scenario){
  let current=structuredClone(historySnapshot),creates=0,selects=0,refreshes=0;const nodes=fakeNodes(),calls=[],views=[];
  const bridge=createBridge({invoke:async(c,p)=>{
    calls.push([c,p]);
    if(c==="get_snapshot")return structuredClone(current);
    if(c==="create_workspace"){
      creates++;assert.equal(p.expectedRevision,current.revision);
      if(scenario==="unknown-before")throw Error("lost acknowledgement");
      current.revision++;current.workspaces.push({id:"2",workspaceEpoch:"8",title:p.title});
      if(scenario==="unknown-after")throw Error("lost acknowledgement");
      return;
    }
    if(c==="select_workspace"){
      selects++;assert.equal(p.workspaceId,"2");assert.equal(p.workspaceEpoch,"8");assert.equal(p.expectedRevision,current.revision);
      if(scenario==="select-unknown")throw Error("lost selection");
      current.revision++;current.selectedWorkspaceId="2";return;
    }
    throw Error("unexpected mutation");
  }});
  const scope={snapshot:structuredClone(current),bridge,bridgeBusy:false,bridgeUncertain:false,view:"chat",document:{activeElement:null},
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},workspaceTitle,workspaceManagementAllowed,
    show(next){scope.view=next;views.push(next)},transcriptView:{hasActiveModel:()=>false,async refresh(){refreshes++}}};
  vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","/** Native sidebar:")+section("function createNativeHistoryView(){","function mutateNative(")+"\nconst fixtureHistory=createNativeHistoryView();function renderNative(){fixtureHistory.update()}renderNative();",scope);
  const row=id=>nodes.get("native-history-list").children.flatMap(r=>r.children).find(b=>b.id==="native-history-open-"+id);
  return {scope,nodes,calls,views,row,counts:()=>[creates,selects,refreshes],async create(){nodes.get("native-history-title").value="Same name";nodes.get("native-history-title").oninput();await nodes.get("native-history-create").onsubmit({preventDefault(){}})},refresh:()=>nodes.get("native-history-refresh").onclick()};
}
test("native history creates once then opens exact new workspace; title search is local only",async()=>{
  const f=nativeHistoryFixture("success");await f.create();
  assert.deepEqual(f.counts(),[1,1,1]);assert.equal(f.scope.snapshot.selectedWorkspaceId,"2");
  assert.deepEqual(f.views,["native-chat"]);assert.ok(f.row("1"));assert.ok(f.row("2"));
  f.nodes.get("native-history-search").value="unmatched";f.nodes.get("native-history-search").oninput();
  assert.equal(f.row("2"),undefined);assert.deepEqual(f.counts(),[1,1,1]);
  f.nodes.get("native-history-search").value="same";f.nodes.get("native-history-search").oninput();
  assert.ok(f.row("1"));assert.ok(f.row("2"));
});
test("native history lost create acknowledgement only refreshes; known creation never repeats after selection error",async()=>{
  for(const scenario of ["unknown-before","unknown-after","select-unknown"]){
    const f=nativeHistoryFixture(scenario);await f.create();
    assert.equal(f.counts()[0],1);
    await f.refresh();
    assert.equal(f.counts()[0],1);assert.equal(f.counts()[2],0);
    if(scenario==="unknown-before"){assert.equal(f.nodes.get("native-history-submit").disabled,true);await f.create();assert.equal(f.counts()[0],1)}
    else{assert.ok(f.row("2"));assert.equal(f.scope.snapshot.selectedWorkspaceId,"1")}
    assert.equal(f.counts()[1],scenario==="select-unknown"?1:0);
  }
});
