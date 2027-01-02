import {renderMarkdown} from "./markdown.mjs";
import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import vm from "node:vm";
import {createBridge,providerCredentialIssue,providerInputIssue,validateSnapshot,validateProviderProfiles,activeModelProfile,validateTranscriptPage,validateModelStatus,validatePriorModelRecovery,transcriptScope,transcriptText,transcriptTextBytes,workspaceTitle,workspaceManagementAllowed} from "./bridge.mjs";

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
  await assert.rejects(b.createProviderProfile(enabledEmpty,endpoint,"bad model","bearer-required",credential));
  await assert.rejects(b.createProviderProfile(enabledEmpty,endpoint,"valid","anonymous",credential));
  await assert.rejects(b.activateProviderProfile(ready,"10",3,"contains spaces"));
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
  return (start==="async function nativeOperation("?app.slice(app.indexOf("function waveConflict("),app.indexOf("async function readProviders("))+app.slice(app.indexOf("function nativeActionFocus("),app.indexOf("async function nativeOperation(")):"")+app.slice(a,b);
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
function modelWorkbench(scenario,windowed=false){
  const restarted=scenario.startsWith("restart"),runtimeBase=restarted?stopped:snap,metadata=restarted?{...disabled,transcriptBody:true}:ready;
  const runtimeSnapshot=revision=>{const s=runtimeBase(revision);return windowed?{...s,capabilities:{...s.capabilities,transcriptWindow:true}}:s};
  let revision=restarted?4:2,rows=restarted?[user]:[],run=restarted?status:null,appendCount=0,sendCount=0,cancelCount=0,unavailable=false,wrongReadback=false;
  const calls=[],nodes=fakeNodes(),notices=[];
  const projectedRows=()=>rows.map((row,i)=>({...row,...(wrongReadback&&i===rows.length-1?{text:"Synthetic mismatched readback"}:{})}));
  const bridge=createBridge({invoke:async(command,payload)=>{
    calls.push([command,payload]);
    if(command==="get_snapshot")return runtimeSnapshot(revision);
    if(command==="get_provider_profiles")return metadata;
    if(command==="read_transcript"){
      assert.equal(payload.expectedRevision,revision);
      const entries=projectedRows().filter(e=>e.revision>payload.afterRevision).slice(0,payload.limit);
      return {workspaceId:"1",workspaceEpoch:"7",revision,entries,nextAfterRevision:null};
    }
    if(command==="read_transcript_window"){
      assert.equal(windowed,true);assert.equal(payload.expectedRevision,revision);
      assert.equal(payload.beforeRevision,null);assert.equal(payload.limit,100);
      const tail=rows.at(-1);
      return {workspaceId:"1",workspaceEpoch:"7",revision,entries:projectedRows(),
        previousBeforeRevision:null,tail:tail?{id:tail.id,revision:tail.revision}:null,priorUserRefs:[]};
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
      revision++;run={...status,revision,runId:String(sendCount),userMessageId:payload.userMessageId};
      return {status:"admitted",runId:run.runId,userMessageId:run.userMessageId,revision};
    }
    if(command==="read_model_run_status"){
      assert.equal(payload.expectedRevision,revision);assert.ok(rows.some(row=>row.id===payload.userMessageId&&row.role==="user"));
      if(scenario==="restart-unavailable"||unavailable)throw Error("synthetic unavailable readback");
      if(run?.userMessageId!==payload.userMessageId)return null;
      if(scenario==="stream"&&run.phase==="dispatch-uncertain"&&!run.cancelRequested)return {...run,revision,preview:"<partial> 你好"};
      return {...run,revision};
    }
    if(command==="cancel_model_run"){
      assert.equal(payload.runId,run.runId);assert.equal(payload.expectedRevision,revision);
      cancelCount++;revision++;run={...run,cancelRequested:true,revision};return {status:"requested",revision};
    }
    throw Error("unexpected command");
  }});
  const scope={snapshot:runtimeSnapshot(revision),providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,view:"native-chat",
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),appendMessageMeta(){},renderMarkdown,copyMessageText(){},
    activeModelProfile,transcriptScope,transcriptText,transcriptTextBytes,
    document:{activeElement:null,body:{}},setTimeout:()=>1,clearTimeout(){},
    notify:message=>notices.push(message),
    async readProviders(s){scope.providers=await bridge.providerProfiles(s);return scope.providers}
  };
  scope.document??={activeElement:null};vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+
    section("function createTranscriptView(){","/** Separate durable catalog UI.")+
    "\nconst fixtureView=createTranscriptView();function renderNative(){fixtureView.update()}renderNative();",scope);
  return {nodes,calls,scope,counts:()=>[appendCount,sendCount,cancelCount],loseReadback(){unavailable=true},mismatchReadback(value){wrongReadback=value},existingBinding(){run={...status,revision,phase:"closed",termination:"remote-outcome-unknown",resultMessageId:null,userMessageId:rows.at(-1).id}},
    async submit(text,toModel){nodes.get("transcript-input").value=text;nodes.get("transcript-input").oninput();return toModel?nodes.get("model-send").onclick():nodes.get("transcript-form").onsubmit({preventDefault(){}})},
    async draftAndSend(){await nodes.get("transcript-refresh").onclick();await this.submit("Synthetic user",true)},
    finish(){revision++;rows.push({id:String(revision),revision,role:"assistant",replyTo:run.userMessageId,text:longBody});run={...run,revision,phase:"closed",resultMessageId:String(revision)}},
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
test("invalid provider inputs stay editable without IPC; a lost native acknowledgement still locks the form",async()=>{
  const nodes=fakeNodes(),calls=[],notices=[];
  const bridge=createBridge({invoke:async command=>{calls.push(command);throw Error("lost acknowledgement")}});
  const scope={snapshot,providers:ready,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,
    providerInputIssue,providerCredentialIssue,transcriptView:{hasActiveModel:()=>false},$:id=>nodes.get(id),el:nodes.make,
    notify:message=>notices.push(message)};
  scope.document??={activeElement:null};vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+
    section("function createProviderView(){","/** Authoritative native records;")+
    "\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  const field=name=>nodes.get("provider-"+name);
  const submit=form=>field(form).onsubmit({preventDefault(){}});
  const endpoint="https://fixture.invalid/v1/chat/completions";
  const secret="synthetic-sensitive";
  const defaults={endpoint,model:"fixture-model",mode:"bearer-required",key:secret,"activate-key":secret};
  for(const [name,bad,hint] of [
    ["endpoint",endpoint+"?key="+secret,/HTTPS/],
    ["endpoint","https://fixture.invalid:0/path",/HTTPS/],
    ["model","invalid model",/模型 ID/],
    ["key",secret+" ",/API Key/],
    ["activate-key"," "+secret,/API Key/],
  ]){
    for(const [id,value] of Object.entries(defaults))field(id).value=value;
    field(name).value=bad;
    let focused=false;
    field(name).focus=()=>{focused=true};
    const activate=name==="activate-key",form=activate?"activate":"create";
    await submit(form);
    assert.equal(focused,true);
    assert.equal(field(activate?"activate-key":"key").value,"");
    assert.match(field("status").textContent,hint);
    assert.equal(field("status").textContent.includes(secret),false);
    assert.equal(scope.bridgeUncertain,false);
    assert.equal(field(form+"-submit").disabled,false);
    assert.deepEqual(calls,[]);
    assert.deepEqual(notices,[]);
  }
  field("activate-key").value=secret;
  await submit("activate");
  assert.equal(scope.bridgeUncertain,true);
  assert.equal(field("activate-submit").disabled,true);
  await submit("activate");
  assert.deepEqual(calls,["activate_provider_profile"]);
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
    providerInputIssue,providerCredentialIssue,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(s=scope.snapshot){scope.providers=await bridge.providerProfiles(s);return scope.providers}};
  scope.document??={activeElement:null};vm.createContext(scope);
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
    scope.document??={activeElement:null};vm.createContext(scope);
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
    const scope={snapshot:s,providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,providerInputIssue,providerCredentialIssue,transcriptView:null,
      $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
      async readProviders(next=scope.snapshot){scope.providers=await bridge.providerProfiles(next);return scope.providers}};
    scope.document??={activeElement:null};vm.createContext(scope);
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
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),appendMessageMeta(){},renderMarkdown,copyMessageText(){},activeModelProfile,transcriptScope,transcriptText,transcriptTextBytes,
    document:{activeElement:null,body:{}},setTimeout:()=>1,clearTimeout(){},notify(){},
    async readProviders(s){scope.providers=await bridge.providerProfiles(s);return scope.providers}};
  scope.document??={activeElement:null};vm.createContext(scope);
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
  const scope={snapshot:s,providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,providerInputIssue,providerCredentialIssue,transcriptView:null,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(next=scope.snapshot){scope.providers=await bridge.providerProfiles(next);return scope.providers}};
  scope.document??={activeElement:null};vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createProviderView(){","/** Authoritative native records;")+"\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  assert.equal(nodes.get("provider-enable").disabled,true);
  assert.match(nodes.get("provider-status").textContent,/仍有未结束/);
  await nodes.get("provider-enable").onclick();assert.equal(attempts,0);
});

test("provider metadata is refused if current native runtime capability disagrees",async()=>{
  const calls=[];
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return ready}});
  await assert.rejects(b.providerProfiles(stopped(2)));
  assert.deepEqual(calls,[["get_provider_profiles",{}]]);
  const missing=createBridge({invoke:async()=>disabled});
  await assert.rejects(missing.providerProfiles(snapshot));
});

function providerWorkbench(initialSnapshot,initialMetadata,scenario){
  const nodes=fakeNodes(),calls=[],cleared=[];
  let s=initialSnapshot,metadata=initialMetadata;
  const bridge=createBridge({invoke:async(c,p)=>{
    calls.push([c,p]);
    if(c==="get_snapshot")return s;
    if(c==="get_provider_profiles")return metadata;
    if(c==="enable_model_runtime"){
      s=snap(2);metadata=enabledEmpty;
      return {status:"enabled",revision:2,transcriptBody:true};
    }
    if(c==="create_provider_profile"||c==="activate_provider_profile"){
      cleared.push(nodes.get("provider-key").value,nodes.get("provider-activate-key").value);
      if(scenario==="lost")throw Error("synthetic ambiguous mutation");
      if(scenario==="denial-drift")metadata={...ready,catalogRevision:4};
      return {status:"denied"};
    }
    throw Error("unexpected command");
  }});
  const scope={snapshot:s,providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,providerInputIssue,providerCredentialIssue,transcriptView:null,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(next=scope.snapshot){try{scope.providers=await bridge.providerProfiles(next)}catch{scope.providers=null}return scope.providers}};
  scope.document??={activeElement:null};vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createProviderView(){","/** Authoritative native records;")+"\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  const render=()=>vm.runInContext("renderNative()",scope);
  const create=async()=>{
    nodes.get("provider-endpoint").value="https://example.invalid/v1/chat/completions";
    nodes.get("provider-model").value="fixture-model";nodes.get("provider-mode").value="bearer-required";
    nodes.get("provider-key").value="synthetic-key";
    await nodes.get("provider-create").onsubmit({preventDefault(){}});
  };
  return {nodes,scope,calls,cleared,render,create};
}

test("editing a provider URL discards its draft key without changing the activation form",()=>{
  const {nodes,calls}=providerWorkbench(snapshot,ready,"denied");
  const endpoint=nodes.get("provider-endpoint"),key=nodes.get("provider-key");
  const activation=nodes.get("provider-activate-key");
  key.value="synthetic-create";
  activation.value="synthetic-existing";
  endpoint.value="https://other.invalid/v1/chat/completions";
  endpoint.oninput();
  assert.equal(key.value,"");
  assert.equal(activation.value,"synthetic-existing");
  assert.deepEqual(calls,[]);
});

test("editing the create destination discards only the previous destination credential draft without IPC",()=>{
  const w=providerWorkbench(snapshot,ready,"denied"),endpoint=w.nodes.get("provider-endpoint"),
    key=w.nodes.get("provider-key"),activateKey=w.nodes.get("provider-activate-key");
  endpoint.value="https://first.invalid/v1/chat/completions";key.value="synthetic-old-key";
  activateKey.value="synthetic-saved-profile-draft";
  endpoint.value="https://second.invalid/v1/chat/completions";endpoint.oninput();
  assert.equal(key.value,"");
  assert.equal(activateKey.value,"synthetic-saved-profile-draft");
  assert.match(w.nodes.get("provider-status").textContent,/服务地址已变更/);
  assert.deepEqual(w.calls,[]);
  assert.equal(endpoint.value,"https://second.invalid/v1/chat/completions");
});

test("settings never permits profile changes from cached active metadata with unavailable or stopped snapshot",async()=>{
  const w=providerWorkbench(snapshot,ready,"denied");
  for(const s of [null,stopped(2),{...snapshot,capabilities:{...snapshot.capabilities,modelSetup:false}}]){
    w.scope.snapshot=s;w.nodes.get("provider-key").value="synthetic-key";
    w.nodes.get("provider-activate-key").value="synthetic-key";w.render();
    assert.equal(w.nodes.get("provider-controls").hidden,true);
    assert.equal(w.nodes.get("provider-create-submit").disabled,true);
    assert.equal(w.nodes.get("provider-activate-submit").disabled,true);
    assert.equal(w.nodes.get("provider-enable").disabled,true);
    assert.equal(w.nodes.get("provider-key").value,"");
    assert.equal(w.nodes.get("provider-activate-key").value,"");
    assert.match(w.nodes.get("provider-status").textContent,/尚未核验/);
    await w.create();
    await w.nodes.get("provider-activate").onsubmit({preventDefault(){}});
    await w.nodes.get("provider-enable").onclick();
  }
  assert.deepEqual(w.calls,[]);
});

test("explicit enable reads fresh runtime snapshot before accepting enabled provider metadata",async()=>{
  const w=providerWorkbench(stopped(2),disabled,"enable");
  await w.nodes.get("provider-enable").onclick();
  assert.deepEqual(w.calls.map(([c])=>c),["enable_model_runtime","get_snapshot","get_provider_profiles"]);
  assert.equal(w.scope.snapshot.capabilities.runtime,true);
  assert.equal(w.scope.providers.runtimeEnabled,true);
  assert.equal(w.nodes.get("provider-controls").hidden,false);
  assert.equal(w.scope.bridgeUncertain,false);
});

test("provider denial must verify unchanged catalog; lost acknowledgment invalidates prior selection",async()=>{
  for(const scenario of ["denied","denial-drift","lost"]){
    const w=providerWorkbench(snapshot,ready,scenario);
    await w.create();
    assert.equal(w.calls.filter(([c])=>c==="create_provider_profile").length,1);
    assert.deepEqual(w.cleared,["",""]);
    assert.equal(w.nodes.get("provider-key").value,"");
    if(scenario==="denied"){
      assert.equal(w.scope.bridgeUncertain,false);assert.deepEqual(w.scope.providers,ready);
      assert.match(w.nodes.get("provider-status").textContent,/未批准模型配置/);
    }else{
      assert.equal(w.scope.bridgeUncertain,true);assert.equal(w.scope.providers,null);
      assert.equal(w.nodes.get("provider-controls").hidden,true);
      assert.match(w.nodes.get("provider-status").textContent,/未确认/);
      await w.create();assert.equal(w.calls.filter(([c])=>c==="create_provider_profile").length,1);
    }
  }
});

test("active native chat exposes explicit model management without auto-invoking setup or send",async()=>{
  const w=modelWorkbench("success"),button=w.nodes.get("model-open-settings");let nextView=null;
  w.scope.show=next=>{nextView=next};
  await w.nodes.get("transcript-refresh").onclick();
  assert.equal(button.hidden,false);
  assert.equal(button.textContent,"切换 / 管理模型");
  assert.equal(button.disabled,false);
  button.onclick();assert.equal(nextView,"settings");assert.deepEqual(w.counts(),[0,0,0]);
  await w.draftAndSend();nextView=null;assert.equal(button.disabled,true);
  button.onclick();assert.equal(nextView,null);assert.deepEqual(w.counts(),[1,1,0]);
});

test("live runtime with unavailable or contradictory provider metadata cannot silently fall back to sending or saving",async()=>{
  const w=modelWorkbench("success");
  await w.nodes.get("transcript-refresh").onclick();
  for(const metadata of [undefined,null,disabled]){
    w.scope.providers=metadata;vm.runInContext("renderNative()",w.scope);
    assert.equal(w.nodes.get("model-send").hidden,true);
    assert.equal(w.nodes.get("model-send").disabled,true);
    assert.equal(w.nodes.get("transcript-input").disabled,true);
    assert.match(w.nodes.get("model-status").textContent,/模型配置尚未核验/);
    await w.nodes.get("model-send").onclick();assert.deepEqual(w.counts(),[0,0,0]);
  }
});

const disconnectSnap={...snapshot,capabilities:{...snapshot.capabilities,modelDisconnect:true}};
const readySession={...ready,sessionUncertain:false};
const disconnected={...readySession,activeProfileId:null,activeProfileRevision:null,
  profiles:[{...profile,credentialStatus:"missing"}]};
test("native session disconnect requires explicit registered capability and exact current profile receipt",async()=>{
  const calls=[];let reply={status:"disconnected",catalogRevision:3,profileId:"10",profileRevision:3};
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.equal(validateSnapshot(disconnectSnap).capabilities.modelDisconnect,true);
  assert.throws(()=>validateSnapshot({...snapshot,capabilities:{...snapshot.capabilities,modelDisconnect:"true"}}));
  assert.throws(()=>validateSnapshot({...snapshot,capabilities:{...snapshot.capabilities,modelSetup:false,modelDisconnect:true}}));
  await assert.rejects(b.disconnectProvider(snapshot,ready));
  await assert.rejects(b.disconnectProvider({...disconnectSnap,capabilities:{...disconnectSnap.capabilities,runtime:false}},readySession));
  await assert.rejects(b.disconnectProvider(disconnectSnap,disconnected));assert.deepEqual(calls,[]);
  assert.deepEqual(await b.disconnectProvider(disconnectSnap,readySession),reply);
  assert.deepEqual(calls,[["forget_provider_credential",{expectedCatalogRevision:3,profileId:"10",profileRevision:3}]]);
  const good={...reply};
  for(const bad of [{...good,catalogRevision:4},{...good,profileRevision:4},{...good,profileId:"11"},{...good,credential:"never"}]){
    reply=bad;await assert.rejects(b.disconnectProvider(disconnectSnap,readySession));
  }
  reply={status:"denied"};assert.deepEqual(await b.disconnectProvider(disconnectSnap,readySession),reply);
});

function disconnectWorkbench(scenario,metadata=readySession,s=disconnectSnap){
  const nodes=fakeNodes(),calls=[];let actual=metadata,count=0;
  const bridge=createBridge({invoke:async(c,p)=>{
    calls.push([c,p]);
    if(c==="get_snapshot")return s;
    if(c==="get_provider_profiles")return actual;
    if(c==="forget_provider_credential"){
      count++;
      assert.deepEqual(p,{expectedCatalogRevision:3,profileId:"10",profileRevision:3});
      assert.equal(nodes.get("provider-key").value,"");assert.equal(nodes.get("provider-activate-key").value,"");
      if(scenario==="lost")throw Error("synthetic lost disconnect receipt");
      if(scenario==="denied")return {status:"denied"};
      if(scenario==="denial-drift"){actual=disconnected;return {status:"denied"}}
      if(scenario==="mismatch")actual={...disconnected,catalogRevision:4};
      else actual={...metadata,activeProfileId:null,activeProfileRevision:null,
        profiles:metadata.profiles.map(row=>({...row,credentialStatus:"missing"}))};
      return {status:"disconnected",catalogRevision:3,profileId:"10",profileRevision:3};
    }
    throw Error("unexpected command");
  }});
  const scope={snapshot:s,providers:metadata,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,providerInputIssue,providerCredentialIssue,transcriptView:null,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(next=scope.snapshot){try{scope.providers=await bridge.providerProfiles(next)}catch{scope.providers=null}return scope.providers}};
  scope.document??={activeElement:null};vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createProviderView(){","/** Authoritative native records;")+"\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  return {nodes,scope,calls,count:()=>count,render:()=>vm.runInContext("renderNative()",scope)};
}
test("disconnect control absent without capability or active profile and locked with active task",async()=>{
  for(const w of [disconnectWorkbench("success",ready,snapshot),disconnectWorkbench("success",disconnected)]){
    const btn=w.nodes.get("provider-disconnect");
    assert.equal(btn.hidden,true);assert.equal(btn.disabled,true);
    await btn.onclick();assert.equal(w.count(),0);assert.deepEqual(w.calls,[]);
  }
  const w=disconnectWorkbench("success");w.scope.transcriptView={hasActiveModel:()=>true};w.render();
  const btn=w.nodes.get("provider-disconnect");assert.equal(btn.hidden,false);assert.equal(btn.disabled,true);
  await btn.onclick();assert.equal(w.count(),0);assert.deepEqual(w.calls,[]);
});
test("real provider renderer verifies session disconnect without deleting profile or retrying uncertain mutation",async()=>{
  const anonymous={...readySession,profiles:[{...profile,mode:"anonymous",credentialStatus:"anonymous"}]};
  for(const [scenario,metadata] of [["success",readySession],["success",anonymous],["denied",readySession],["denial-drift",readySession],["lost",readySession],["mismatch",readySession]]){
    const w=disconnectWorkbench(scenario,metadata),btn=w.nodes.get("provider-disconnect");
    assert.equal(btn.hidden,false);assert.equal(btn.disabled,false);
    w.nodes.get("provider-key").value="synthetic draft";
    w.nodes.get("provider-activate-key").value="synthetic draft";
    await btn.onclick();assert.equal(w.count(),1);
    assert.equal(w.nodes.get("provider-key").value,"");assert.equal(w.nodes.get("provider-activate-key").value,"");
    if(scenario==="success"){
      assert.equal(w.scope.bridgeUncertain,false);assert.equal(w.scope.providers.catalogRevision,3);
      assert.equal(w.scope.providers.activeProfileId,null);assert.equal(w.scope.providers.profiles[0].state,"enabled");
      assert.equal(w.scope.providers.profiles[0].credentialStatus,"missing");
      assert.equal(btn.hidden,true);assert.match(w.nodes.get("provider-status").textContent,/配置仍保留/);
    }else if(scenario==="denied"){
      assert.equal(w.scope.bridgeUncertain,false);assert.deepEqual(w.scope.providers,metadata);
      assert.equal(btn.hidden,false);assert.match(w.nodes.get("provider-status").textContent,/未批准断开/);
    }else{
      assert.equal(w.scope.bridgeUncertain,true);assert.equal(w.scope.providers,null);
      assert.equal(btn.hidden,true);assert.match(w.nodes.get("provider-status").textContent,/未确认/);
    }
    if(scenario!=="denied"){await btn.onclick();assert.equal(w.count(),1)}
    assert.ok(!w.calls.some(([c])=>c==="send_model_message"||c==="activate_provider_profile"));
  }
});

test("new native session-uncertainty schema cannot be absent, malformed or accepted by legacy capability",async()=>{
  const sticky={...readySession,sessionUncertain:true},calls=[];
  let reply=readySession;
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.providerProfiles(disconnectSnap),readySession);
  for(const bad of [ready,{...readySession,sessionUncertain:"false"},{...readySession,sessionUncertain:null}]){
    reply=bad;await assert.rejects(b.providerProfiles(disconnectSnap));
  }
  reply=readySession;await assert.rejects(b.providerProfiles(snapshot));
  reply=sticky;assert.deepEqual(await b.providerProfiles(disconnectSnap),sticky);
  assert.equal(activeModelProfile(sticky),null);
  const before=calls.length;
  await assert.rejects(b.disconnectProvider(disconnectSnap,sticky));
  await assert.rejects(b.activateProviderProfile(sticky,"10",3,"synthetic"));
  await assert.rejects(b.createProviderProfile(sticky,"https://example.invalid/v1/chat/completions","fixture-model","bearer-required","synthetic"));
  await assert.rejects(b.sendModelMessage(disconnectSnap,"3",sticky));
  assert.equal(calls.length,before);
});

function otherTaskSnapshot(phase,capabilities=disconnectSnap.capabilities){
  return {...disconnectSnap,capabilities,
    workspaces:[...snapshot.workspaces,{id:"2",workspaceEpoch:"8",title:"Other"}],
    runs:[{id:"2",workspaceId:"2",workspaceEpoch:"8",phase,cancelRequested:false,resultState:"none"}]};
}
test("global native running/stopping/uncertain task blocks every provider mutation even with no renderer-local model",async()=>{
  for(const phase of ["running","stopping","dispatch-uncertain"]){
    const w=disconnectWorkbench("success",readySession,otherTaskSnapshot(phase));
    assert.equal(w.nodes.get("provider-create-submit").disabled,true);
    assert.equal(w.nodes.get("provider-activate-submit").disabled,true);
    assert.equal(w.nodes.get("provider-disconnect").disabled,true);
    assert.match(w.nodes.get("provider-status").textContent,/结束后才能更改/);
    await w.nodes.get("provider-create").onsubmit({preventDefault(){}});
    await w.nodes.get("provider-activate").onsubmit({preventDefault(){}});
    await w.nodes.get("provider-disconnect").onclick();
    assert.deepEqual(w.calls,[]);
  }
  const queued=disconnectWorkbench("success",readySession,otherTaskSnapshot("queued"));
  assert.equal(queued.nodes.get("provider-create-submit").disabled,false);
  assert.equal(queued.nodes.get("provider-disconnect").disabled,false);
});
test("sticky native session uncertainty survives read-only refresh and does not authorize reconnect or disconnect",async()=>{
  for(const [s,metadata] of [[disconnectSnap,{...readySession,sessionUncertain:true}],
    [{...disconnectSnap,capabilities:{...disconnectSnap.capabilities,runtime:false}},{...disabled,sessionUncertain:true}]]){
    const w=disconnectWorkbench("success",metadata,s);
    w.scope.bridgeUncertain=true;w.render();
    await w.nodes.get("provider-refresh").onclick();
    assert.equal(w.scope.bridgeUncertain,false);
    assert.equal(w.scope.providers.sessionUncertain,true);
    assert.match(w.nodes.get("provider-status").textContent,/重启应用/);
    for(const id of ["provider-create-submit","provider-activate-submit","provider-disconnect","provider-enable"])
      assert.equal(w.nodes.get(id).disabled,true);
    await w.nodes.get("provider-create").onsubmit({preventDefault(){}});
    await w.nodes.get("provider-activate").onsubmit({preventDefault(){}});
    await w.nodes.get("provider-disconnect").onclick();await w.nodes.get("provider-enable").onclick();
    assert.deepEqual(w.calls.map(([c])=>c),["get_snapshot","get_provider_profiles"]);
  }
});
test("global busy model send remains disabled and shortcut cannot silently save instead",async()=>{
  const w=modelWorkbench("success"),input=w.nodes.get("transcript-input"),form=w.nodes.get("transcript-form");
  let fallbackSaves=0;form.requestSubmit=()=>fallbackSaves++;
  await w.nodes.get("transcript-refresh").onclick();
  input.value="Synthetic user";input.oninput();
  for(const phase of ["running","stopping","dispatch-uncertain"]){
    w.scope.snapshot=otherTaskSnapshot(phase,snapshot.capabilities);vm.runInContext("renderNative()",w.scope);
    assert.equal(w.nodes.get("model-send").hidden,false);assert.equal(w.nodes.get("model-send").disabled,true);
    assert.equal(w.nodes.get("transcript-save").disabled,false);
    assert.match(w.nodes.get("model-status").textContent,/暂不能发送/);
    input.onkeydown({key:"Enter",ctrlKey:true,preventDefault(){}});
    await w.nodes.get("model-send").onclick();
  }
  assert.equal(fallbackSaves,0);assert.deepEqual(w.counts(),[0,0,0]);
  w.scope.snapshot=otherTaskSnapshot("queued",snapshot.capabilities);vm.runInContext("renderNative()",w.scope);
  assert.equal(w.nodes.get("model-send").disabled,false);
  w.scope.snapshot=disconnectSnap;w.scope.providers={...readySession,sessionUncertain:true};vm.runInContext("renderNative()",w.scope);
  assert.equal(w.nodes.get("model-send").hidden,true);assert.equal(w.nodes.get("model-send").disabled,true);
  assert.match(w.nodes.get("model-status").textContent,/重启应用/);
  await w.nodes.get("model-send").onclick();assert.deepEqual(w.counts(),[0,0,0]);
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
  const busy={...s,runs:[{id:"9",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"}]};
  await assert.rejects(b.createWorkspaceForChat(busy,"Same name"));assert.equal(calls.length,count);
  next={...good,capabilities:{...good.capabilities,modelSetup:false}};await assert.rejects(b.createWorkspaceForChat(s,"Same name"));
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
  scope.document??={activeElement:null};vm.createContext(scope);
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

const lifecycleSnap={...disconnectSnap,capabilities:{...disconnectSnap.capabilities,modelProfileLifecycle:true}};
const otherProfile={id:"11",revision:2,model:"other-fixture",mode:"anonymous",state:"disabled",credentialStatus:"missing"};
const lifecycleKnown={...readySession,profiles:[profile,otherProfile]};
const lifecycleAfter=(p,state)=>({...lifecycleKnown,catalogRevision:4,activeProfileId:null,activeProfileRevision:null,
  profiles:lifecycleKnown.profiles.map(row=>({...row,credentialStatus:"missing",...(row.id===p.id?{state,revision:p.revision+1}:{})}))});
test("profile lifecycle capability and exact versioned consent payload reject invalid scope, state and receipt",async()=>{
  const calls=[];let reply={status:"state-changed",catalogRevision:4,profileId:"11",profileRevision:3,state:"enabled"};
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.equal(validateSnapshot(lifecycleSnap).capabilities.modelProfileLifecycle,true);
  assert.throws(()=>validateSnapshot({...lifecycleSnap,capabilities:{...lifecycleSnap.capabilities,modelProfileLifecycle:"true"}}));
  assert.throws(()=>validateSnapshot({...lifecycleSnap,capabilities:{...lifecycleSnap.capabilities,modelDisconnect:false}}));
  for(const [s,k,id,rev,state] of [[disconnectSnap,lifecycleKnown,"11",2,"enabled"],
    [lifecycleSnap,lifecycleKnown,"11",1,"enabled"],[lifecycleSnap,lifecycleKnown,"11",2,"disabled"],
    [lifecycleSnap,lifecycleKnown,"11",2,"bad"],[otherTaskSnapshot("running",lifecycleSnap.capabilities),lifecycleKnown,"11",2,"enabled"],
    [lifecycleSnap,{...lifecycleKnown,sessionUncertain:true},"11",2,"enabled"]])await assert.rejects(b.setProviderProfileState(s,k,id,rev,state));
  assert.deepEqual(calls,[]);
  const good={...reply};assert.deepEqual(await b.setProviderProfileState(lifecycleSnap,lifecycleKnown,"11",2,"enabled"),good);
  assert.deepEqual(calls,[["set_provider_profile_state",{expectedCatalogRevision:3,profileId:"11",profileRevision:2,state:"enabled"}]]);
  for(const bad of [{...good,profileId:"10"},{...good,profileRevision:2},{...good,catalogRevision:5},{...good,state:"removed"},{...good,credential:"never"}]){
    reply=bad;await assert.rejects(b.setProviderProfileState(lifecycleSnap,lifecycleKnown,"11",2,"enabled"));
  }
  reply={status:"denied"};assert.deepEqual(await b.setProviderProfileState(lifecycleSnap,lifecycleKnown,"11",2,"enabled"),reply);
});
function lifecycleFixture(scenario,s=lifecycleSnap){
  const nodes=fakeNodes(),calls=[];let actual=lifecycleKnown;
  const bridge=createBridge({invoke:async(c,p)=>{
    calls.push([c,p]);if(c==="get_snapshot")return s;if(c==="get_provider_profiles")return structuredClone(actual);
    if(c!=="set_provider_profile_state")throw Error("unexpected command");
    assert.deepEqual(Object.keys(p).sort(),["expectedCatalogRevision","profileId","profileRevision","state"]);
    assert.equal(nodes.get("provider-key").value,"");assert.equal(nodes.get("provider-activate-key").value,"");
    const row=actual.profiles.find(r=>r.id===p.profileId);
    if(scenario==="denied")return {status:"denied"};
    if(scenario==="lost-before")throw Error("unknown outcome");
    actual=lifecycleAfter(row,p.state);
    if(scenario==="lost-after")throw Error("unknown acknowledgement");
    if(scenario==="peer-drift")actual={...actual,profiles:actual.profiles.map(r=>r.id!==row.id?{...r,revision:r.revision+1}:r)};
    if(scenario==="denial-drift")return {status:"denied"};
    return {status:"state-changed",catalogRevision:4,profileId:p.profileId,profileRevision:p.profileRevision+1,state:p.state};
  }});
  const scope={snapshot:s,providers:lifecycleKnown,bridge,bridgeBusy:false,bridgeUncertain:false,activeModelProfile,transcriptView:null,
    $:id=>nodes.get(id),el:(_,text)=>({...nodes.make(),textContent:text??""}),notify(){},
    async readProviders(next=scope.snapshot){try{scope.providers=await bridge.providerProfiles(next)}catch{scope.providers=null}return scope.providers}};
  scope.document??={activeElement:null};vm.createContext(scope);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createProviderView(){","/** Authoritative native records;")+"\nconst fixtureProvider=createProviderView();function renderNative(){fixtureProvider.update()}renderNative();",scope);
  const button=id=>nodes.get("provider-list").children.flatMap(r=>r.children.flatMap(c=>c.children??[])).find(b=>b.id===id);
  const count=()=>calls.filter(([c])=>c==="set_provider_profile_state").length;
  return {nodes,scope,calls,button,count,render:()=>vm.runInContext("renderNative()",scope),refresh:()=>nodes.get("provider-refresh").onclick()};
}
test("native profile lifecycle renderer verifies all rows, removal tombstone, denies without mutation and all credentials retired",async()=>{
  for(const [scenario,id,target,state] of [["success","provider-state-enabled-11",otherProfile,"enabled"],["success","provider-state-disabled-10",profile,"disabled"],["success","provider-state-removed-10",profile,"removed"],["denied","provider-state-removed-10",profile,"removed"]]){
    const f=lifecycleFixture(scenario),btn=f.button(id);
    assert.ok(btn);assert.equal(btn.disabled,false);
    f.nodes.get("provider-key").value="fixture";f.nodes.get("provider-activate-key").value="fixture";
    await btn.onclick();assert.equal(f.count(),1);assert.equal(f.scope.bridgeUncertain,false);
    if(scenario==="denied")assert.deepEqual(f.scope.providers,lifecycleKnown);
    else {assert.deepEqual(f.scope.providers,lifecycleAfter(target,state));assert.equal(activeModelProfile(f.scope.providers),null);if(state==="removed")assert.equal(f.button(id),undefined)}
    assert.ok(!f.calls.some(([c])=>c==="send_model_message"||c==="activate_provider_profile"));
  }
  assert.equal(lifecycleFixture("success",disconnectSnap).button("provider-state-removed-10"),undefined);
  const busy=lifecycleFixture("success",otherTaskSnapshot("running",lifecycleSnap.capabilities));
  assert.equal(busy.button("provider-state-removed-10").disabled,true);
  await busy.button("provider-state-removed-10").onclick();assert.equal(busy.count(),0);
});
test("unknown profile lifecycle outcome stays blocked, exact read-only reconciliation may settle without replay",async()=>{
  for(const scenario of ["lost-before","lost-after","peer-drift","denial-drift"]){
    const f=lifecycleFixture(scenario),btn=f.button("provider-state-disabled-10");
    await btn.onclick();assert.equal(f.count(),1);assert.equal(f.scope.bridgeUncertain,true);
    await f.refresh();assert.equal(f.count(),1);
    if(["lost-after","denial-drift"].includes(scenario)){
      assert.deepEqual(f.scope.providers,lifecycleAfter(profile,"disabled"));assert.match(f.nodes.get("provider-status").textContent,/已核验配置状态变更/);
    }else{
      assert.match(f.nodes.get("provider-status").textContent,/尚未核验/);assert.equal(f.nodes.get("provider-create-submit").disabled,true);
      await btn.onclick();assert.equal(f.count(),1);
    }
  }
});

test("model-only settings routes an unselected workspace to the real workspace controls without creating or selecting",async()=>{
  const w=disconnectWorkbench("success");let view=null,reads=0,focused=null;
  w.scope.show=x=>{view=x};w.scope.transcriptView={hasActiveModel:()=>false,refresh:async()=>{reads++}};
  for(const id of ["native-workspace-title","native-workspace-choice"])w.nodes.get(id).focus=()=>{focused=id};
  const button=w.nodes.get("provider-open-chat");
  for(const workspaces of [[],disconnectSnap.workspaces]){
    w.scope.snapshot={...disconnectSnap,workspaces,selectedWorkspaceId:null,capabilities:{...disconnectSnap.capabilities,workspaces:true}};
    w.render();assert.equal(button.hidden,false);assert.equal(button.disabled,false);
    assert.equal(button.textContent,workspaces.length?"选择原生工作区":"创建原生工作区");
    await button.onclick();assert.equal(view,"team");assert.equal(focused,workspaces.length?"native-workspace-choice":"native-workspace-title");
    assert.deepEqual(w.calls,[]);assert.equal(reads,0);
  }
  w.scope.snapshot={...disconnectSnap,selectedWorkspaceId:null};w.render();assert.equal(button.hidden,true);
  view=null;await button.onclick();assert.equal(view,null);
  assert.deepEqual(w.calls,[]);
});

test("native chat onboarding directs focus to verified enable, new profile, or saved-profile activation without mutation",()=>{
  const w=modelWorkbench("success"),button=w.nodes.get("model-open-settings");let opened=null,focused=null;
  let category=null;
  w.scope.show=x=>{opened=x;category=null};
  w.scope.syncSettingsStatus=filter=>{category=filter};
  for(const id of ["provider-enable","provider-endpoint","provider-choice","provider-refresh"])w.nodes.get(id).focus=()=>{focused=id};
  const set=(s,metadata)=>{
    w.scope.snapshot=s;w.scope.providers=metadata;
    vm.runInContext("renderNative()",w.scope);
    button.onclick();assert.equal(opened,"settings");assert.equal(category,"providers");
    assert.deepEqual(w.counts(),[0,0,0]);
  };
  set(stopped(2),disabled);assert.equal(button.textContent,"启用模型服务");assert.equal(focused,"provider-enable");
  set(snap(2),enabledEmpty);assert.equal(button.textContent,"连接模型");assert.equal(focused,"provider-endpoint");
  const inactive={...ready,activeProfileId:null,activeProfileRevision:null,profiles:[{...profile,credentialStatus:"missing"}]};
  set(snap(2),inactive);assert.equal(button.textContent,"启用已有模型");assert.equal(focused,"provider-choice");
  w.nodes.get("provider-choice").disabled=true;w.nodes.get("provider-endpoint").disabled=true;
  set(snap(2),inactive);assert.equal(focused,"provider-refresh");
  set(snap(2),null);assert.equal(button.textContent,"读取 / 配置模型");assert.equal(focused,"provider-refresh");
});

test("current verified model identity remains visible independently of the last terminal model outcome",async()=>{
  const w=modelWorkbench("success"),chip=w.nodes.get("transcript-model-selection");
  await w.draftAndSend();w.finish();await w.nodes.get("model-check").onclick();
  assert.equal(w.nodes.get("model-status").textContent,"已核验原生模型回复。");
  assert.equal(chip.textContent,"当前模型：fixture-model · #10 / v3");
  const other={id:"11",revision:4,model:"new-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"};
  w.scope.providers={...ready,catalogRevision:4,profiles:[other],activeProfileId:"11",activeProfileRevision:4};
  vm.runInContext("renderNative()",w.scope);
  assert.equal(chip.textContent,"当前模型：new-model · #11 / v4");
  assert.equal(w.nodes.get("model-status").textContent,"已核验原生模型回复。");
  w.scope.providers=null;vm.runInContext("renderNative()",w.scope);
  assert.equal(chip.textContent,"模型配置尚未核验");
  assert.equal(w.nodes.get("model-send").disabled,true);
  w.scope.snapshot={...w.scope.snapshot,capabilities:{...w.scope.snapshot.capabilities,modelSetup:false}};
  vm.runInContext("renderNative()",w.scope);assert.equal(w.nodes.get("transcript-model-context").hidden,true);
  assert.deepEqual(w.counts(),[1,1,0]);
});
test("return from model settings opens only exact selected native workspace and read-only transcript refresh",async()=>{
  const w=disconnectWorkbench("success");let view=null,reads=0;
  w.scope.show=x=>{view=x};w.scope.transcriptView={hasActiveModel:()=>false,refresh:async()=>{reads++}};
  w.render();const button=w.nodes.get("provider-open-chat");assert.equal(button.hidden,false);
  await button.onclick();assert.equal(view,"native-chat");assert.equal(reads,1);assert.deepEqual(w.calls,[]);
  w.scope.snapshot={...disconnectSnap,selectedWorkspaceId:null};w.render();assert.equal(button.hidden,true);
  await button.onclick();assert.equal(reads,1);
  w.scope.snapshot=disconnectSnap;w.scope.bridgeBusy=true;w.render();assert.equal(button.disabled,true);
  await button.onclick();assert.equal(reads,1);
});

test("temporary model text stays outside both legacy and windowed transcript and clears at completion, cancel or lost readback",async()=>{
  for(const windowed of [false,true])for(const outcome of ["complete","cancel","unavailable"]){
    const w=modelWorkbench("stream",windowed),live=w.nodes.get("live-text"),region=w.nodes.get("live-reply");
    await w.draftAndSend();await w.nodes.get("model-check").onclick();
    assert.equal(region.hidden,false);assert.equal(live.textContent,"<partial> 你好");
    assert.equal(w.nodes.get("transcript-entries").children.length,1);
    w.scope.view="settings";vm.runInContext("renderNative()",w.scope);
    assert.equal(region.hidden,true);assert.equal(live.textContent,"");
    w.scope.view="native-chat";await w.nodes.get("model-check").onclick();
    assert.equal(region.hidden,false);assert.equal(live.textContent,"<partial> 你好");
    if(outcome==="complete"){w.finish();await w.nodes.get("model-check").onclick()}
    else if(outcome==="cancel"){await w.nodes.get("model-cancel").onclick();assert.equal(region.hidden,true);w.finishCancelled();await w.nodes.get("model-check").onclick()}
    else {w.loseReadback();await w.nodes.get("model-check").onclick();assert.match(w.nodes.get("model-status").textContent,/尚未确认/)}
    assert.equal(live.textContent,"");assert.equal(region.hidden,true);
    assert.equal(w.nodes.get("transcript-entries").children.length,outcome==="complete"?2:1);
    assert.deepEqual(w.counts(),[1,1,outcome==="cancel"?1:0]);
    if(windowed)assert.ok(w.calls.every(([c])=>c!=="read_transcript"));
  }
  assert.deepEqual(validateModelStatus({...status,preview:"  "},snap(4),"3"),{...status,preview:"  "});
  for(const bad of [{cancelRequested:true},{phase:"closed",resultMessageId:"5"},{preview:"x".repeat(262145)},
    {preview:"中".repeat(90000)},{preview:"a\0b"},{preview:"\ud800"},{preview:1},{workspaceEpoch:"8"},{revision:3},
    {extra:"fixture"}])assert.throws(()=>validateModelStatus({...status,preview:"partial",...bad},snap(4),"3"));
  assert.throws(()=>validateModelStatus({...status,preview:"partial"},stopped(4),"3"));
});

test("verified save-only record retires prior terminal model status without altering history or dispatching",async()=>{
  for(const windowed of [false,true])for(const outcome of ["success","denied","cancel"]){
    const w=modelWorkbench(outcome,windowed);
    await w.draftAndSend();
    if(outcome==="success"){w.finish();await w.nodes.get("model-check").onclick()}
    if(outcome==="cancel"){
      await w.nodes.get("model-check").onclick();await w.nodes.get("model-cancel").onclick();
      w.finishCancelled();await w.nodes.get("model-check").onclick();
    }
    const previous=w.nodes.get("model-status").textContent;
    assert.match(previous,outcome==="success"?/已核验原生模型回复/:outcome==="denied"?/未批准发送/:/远端结果不确定/);
    const before=w.nodes.get("transcript-entries").children.map(row=>row.textContent);
    assert.equal(before.length,outcome==="success"?2:1);
    await w.submit("Second note only",false);
    const after=w.nodes.get("transcript-entries").children.map(row=>row.textContent);
    assert.deepEqual(after,[...before,"Second note only"]);
    assert.match(w.nodes.get("model-status").textContent,/当前模型：fixture-model/);
    assert.notEqual(w.nodes.get("model-status").textContent,previous);
    assert.deepEqual(w.counts(),[2,1,outcome==="cancel"?1:0]);
    await w.nodes.get("transcript-refresh").onclick();
    assert.match(w.nodes.get("model-status").textContent,/当前模型：fixture-model/);
    assert.deepEqual(w.counts(),[2,1,outcome==="cancel"?1:0]);
  }
});

test("explicit send of a verified saved tail dispatches its existing ID exactly once without another append",async()=>{
  for(const windowed of [false,true]){
    const w=modelWorkbench("success",windowed),saved=w.nodes.get("model-send-saved");
    await w.nodes.get("transcript-refresh").onclick();await w.submit("Saved, now send explicitly",false);
    assert.deepEqual(w.counts(),[1,0,0]);assert.equal(saved.hidden,false);
    assert.match(saved.textContent,/#3/);
    await saved.onclick();
    assert.deepEqual(w.counts(),[1,1,0]);assert.equal(saved.hidden,true);
    const sendAt=w.calls.findIndex(([c])=>c==="send_model_message");
    assert.ok(w.calls.slice(0,sendAt).some(([c,p])=>c==="read_model_run_status"&&p.userMessageId==="3"));
    assert.equal(w.calls[sendAt][1].userMessageId,"3");
    await saved.onclick();assert.deepEqual(w.counts(),[1,1,0]);
    w.finish();await w.nodes.get("model-check").onclick();
    assert.equal(w.nodes.get("transcript-entries").children.length,2);
    assert.equal(saved.hidden,true);
  }
});

test("saved-tail preflight refuses changed text, unavailable status, existing binding and unknown prior admission",async()=>{
  for(const windowed of [false,true]){
    for(const reason of ["changed","unavailable","bound"]){
      const w=modelWorkbench("success",windowed),saved=w.nodes.get("model-send-saved");
      await w.nodes.get("transcript-refresh").onclick();await w.submit("Saved only",false);
      if(reason==="changed")w.mismatchReadback(true);
      else if(reason==="unavailable")w.loseReadback();
      else w.existingBinding();
      await saved.onclick();assert.deepEqual(w.counts(),[1,0,0]);
      assert.equal(saved.hidden,true);await saved.onclick();assert.deepEqual(w.counts(),[1,0,0]);
      assert.match(w.nodes.get("model-saved-hint").textContent,reason==="bound"?/已有原生运行记录/:/本次未发送/);
    }
    const uncertain=modelWorkbench("unknown",windowed);
    await uncertain.draftAndSend();
    const saved=uncertain.nodes.get("model-send-saved");assert.equal(saved.hidden,true);
    await saved.onclick();assert.deepEqual(uncertain.counts(),[1,1,0]);
    const denied=modelWorkbench("denied",windowed);await denied.draftAndSend();
    const deniedSaved=denied.nodes.get("model-send-saved");
    assert.equal(deniedSaved.hidden,false);await deniedSaved.onclick();
    assert.deepEqual(denied.counts(),[1,2,0]); // explicit second native consent, not duplicate append or auto retry
    assert.match(denied.nodes.get("model-status").textContent,/未批准发送/);
  }
});

test("new deliberate send replaces terminal presentation exactly once, while in-flight or unverified save remains guarded",async()=>{
  for(const windowed of [false,true]){
    const w=modelWorkbench("success",windowed);
    await w.draftAndSend();
    // The first admitted run cannot be replaced even by a save-only click.
    await w.submit("Unadmitted note",false);assert.deepEqual(w.counts(),[1,1,0]);
    w.finish();await w.nodes.get("model-check").onclick();
    await w.submit("Second actual model message",true);
    assert.deepEqual(w.counts(),[2,2,0]);
    assert.match(w.nodes.get("model-status").textContent,/等待真实回复/);
    const requests=w.calls.filter(([c])=>c==="send_model_message").map(([,p])=>p.userMessageId);
    assert.deepEqual(requests,["3","6"]);
    w.finish();await w.nodes.get("model-check").onclick();
    assert.equal(w.nodes.get("model-status").textContent,"已核验原生模型回复。");
    assert.equal(w.nodes.get("transcript-entries").children.length,4);
    w.mismatchReadback(true);await w.submit("Third record, readback initially wrong",false);
    assert.equal(w.scope.bridgeUncertain,true);
    assert.match(w.nodes.get("transcript-status").textContent,/尚待核验/);
    assert.equal(w.nodes.get("model-send").disabled,true);
    assert.equal(w.nodes.get("transcript-save").disabled,true);
    assert.equal(w.nodes.get("model-status").textContent,"已核验原生模型回复。");
    await w.submit("Never resend",true);assert.deepEqual(w.counts(),[3,2,0]);
    w.mismatchReadback(false);await w.nodes.get("transcript-refresh").onclick();
    assert.equal(w.scope.bridgeUncertain,false);
    assert.match(w.nodes.get("model-status").textContent,/当前模型：fixture-model/);
    assert.equal(w.nodes.get("transcript-entries").children.length,5);
    assert.deepEqual(w.counts(),[3,2,0]);
  }
});

test("model setup guide follows verified progress and hides during uncertain changes",()=>{
  const w=providerWorkbench(stopped(2),disabled,"denied");
  const guide=w.nodes.get("provider-guide");
  assert.match(guide.textContent,/第 1 步/);
  w.scope.snapshot=snapshot;
  w.scope.providers=enabledEmpty;w.render();
  assert.match(guide.textContent,/第 2 步.*创建模型配置/);
  w.scope.providers={...ready,activeProfileId:null,activeProfileRevision:null};w.render();
  assert.match(guide.textContent,/选择已有配置/);
  w.scope.providers=ready;w.render();
  assert.match(guide.textContent,/第 3 步.*发送给模型/);
  w.scope.bridgeUncertain=true;w.render();
  assert.equal(guide.hidden,true);
  assert.equal(guide.textContent,"");
  assert.deepEqual(w.calls,[]);
});

const listingSnapshot={...snapshot,capabilities:{...snapshot.capabilities,modelDisconnect:true,modelLocalTransport:true,modelListing:true}};
const listingCatalog={...enabledEmpty,sessionUncertain:false};
const chatUrl="https://api.example.com/v1/chat/completions";
const modelsUrl="https://api.example.com/v1/models";
test("listing rejects mismatched destinations, stale capability, local keys and malformed replies",async()=>{
  const calls=[];
  let response={status:"denied"};
  const bridge=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  const request=(changes={})=>bridge.listProviderModels(...Object.values({
    snapshot:listingSnapshot,catalog:listingCatalog,endpoint:chatUrl,listing:modelsUrl,
    transport:"public-https",credential:null,...changes
  }));
  for(const bad of [
    {snapshot},{catalog:{...listingCatalog,sessionUncertain:true}},
    {listing:"https://other.example.com/v1/models"},{listing:modelsUrl+"?key=x"},
    {endpoint:"http://127.0.0.1:11434/v1/chat/completions",listing:"http://127.0.0.1:11434/v1/models",
      transport:"local-loopback-anonymous",credential:"fixture"}
  ])await assert.rejects(request(bad));
  assert.deepEqual(calls,[]);
  assert.deepEqual(await request(),{status:"denied"});
  assert.deepEqual(calls,[["list_provider_models",{expectedCatalogRevision:0,endpoint:chatUrl,listing:modelsUrl,transport:"public-https",credential:null}]]);
  for(response of [{status:"listed",models:["a","a"]},{status:"listed",models:["<b>"]},
    {status:"listed",models:Array.from({length:513},(_,i)=>String(i))},{status:"denied",models:[]},
    {status:"listed",models:["id"],endpoint:chatUrl}])await assert.rejects(request());
  response={status:"listed",models:["example/a:1","example-b"]};
  assert.deepEqual(await request(),response);
});

test("a late model list cannot repopulate the form after the user edits the endpoint",async()=>{
  const w=providerWorkbench(listingSnapshot,listingCatalog,"denied");
  let resolve;
  w.scope.bridge={listProviderModels:()=>new Promise(done=>{resolve=done})};
  const node=id=>w.nodes.get(id);
  node("model-listing").open=true;
  node("provider-transport").value="public-https";
  node("provider-endpoint").value=chatUrl;
  node("listing-url").value=modelsUrl;
  node("listing-key").value="synthetic";
  const pending=node("listing-form").onsubmit({preventDefault(){}});
  assert.equal(node("listing-key").value,"");
  node("provider-endpoint").value="https://other.example.com/v1/chat/completions";
  node("provider-endpoint").oninput();
  resolve({status:"listed",models:["stale"]});
  await pending;
  assert.equal(node("listing-results").hidden,true);
  assert.equal(node("listing-results").children.length,0);
  assert.equal(node("listing-url").value,"");
});

test("discovery bridge requires actual anonymous capability, exact bounded model IDs and current readback",async()=>{
  const s={...snapshot,capabilities:{...snapshot.capabilities,modelDiscovery:true,modelDisconnect:true,modelLocalTransport:true}};
  const anonymous={...ready,sessionUncertain:false,profiles:[{...profile,mode:"anonymous",credentialStatus:"anonymous",transport:"local-loopback-anonymous"}]};
  const target="http://127.0.0.1:4446/explicit/models";
  const receipt={catalogRevision:3,profileId:"10",profileRevision:3};
  let reply={status:"listed",...receipt,modelIds:["fixture-model","other/model+v1"]};
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.equal(validateSnapshot(s).capabilities.modelDiscovery,true);
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,modelDiscovery:"yes"}}));
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,modelDisconnect:false}}));
  for(const [state,p,url] of [
    [snapshot,anonymous,target],
    [s,{...anonymous,profiles:[{...profile,transport:"public-https"}]},"https://example.invalid/models"],
    [s,anonymous,"http://localhost:4446/models"],
    [s,anonymous,"http://127.0.0.1:4446/models?key=x"],
    [s,{...anonymous,sessionUncertain:true},target]
  ])await assert.rejects(b.discoverProviderModels(state,p,url));
  assert.equal(calls.length,0);
  assert.deepEqual(await b.discoverProviderModels(s,anonymous,target),reply);
  assert.deepEqual(calls,[["discover_provider_models",{expectedCatalogRevision:3,profileId:"10",profileRevision:3,destination:target}]]);
  for(const bad of [
    {...reply,modelIds:["x","x"]},
    {...reply,modelIds:["<script>"]},
    {...reply,modelIds:Array.from({length:513},(_,i)=>"m"+i)},
    {...reply,profileRevision:2},
    {...reply,credential:"never"},
    {...reply,modelIds:[]}
  ]){reply=bad;await assert.rejects(b.discoverProviderModels(s,anonymous,target))}
  reply={status:"denied",...receipt};assert.deepEqual(await b.discoverProviderModels(s,anonymous,target),reply);
  reply={status:"unsupported-or-empty",...receipt,httpStatus:404};assert.deepEqual(await b.discoverProviderModels(s,anonymous,target),reply);
  reply={...reply,httpStatus:401};await assert.rejects(b.discoverProviderModels(s,anonymous,target));
});
