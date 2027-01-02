/** Synthetic host only. Tests actual bridge and renderer, not native execution. */
import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import vm from "node:vm";
import {createBridge,validateSnapshot,validateTeamSetup,teamCatalogScope,validateTeamCatalog,teamCatalogIndex,teamEditPayload,teamActionScope} from "./bridge.mjs";
import {manualTaskMutable} from "./team-manual-lifecycle.mjs";

const base={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Desk"}],selectedWorkspaceId:"1",runs:[],
  capabilities:{runtime:false,teams:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true}};
const enabled=(revision=5)=>({...base,revision,capabilities:{...base.capabilities,teamCatalog:true,teamManualLifecycle:true}});
const disabledSetup={revision:5,bodyStorage:false,teamStorage:false,teamEnabled:false,runtimeEnabled:false};
const enabledSetup={revision:5,bodyStorage:true,teamStorage:true,teamEnabled:true,runtimeEnabled:false};
const setupDenied={status:"denied",revision:5,bodyStorage:false,teamStorage:false,teamEnabled:false};
const setupSuccess={status:"enabled",revision:5,bodyStorage:true,teamStorage:true,teamEnabled:true};
const owner={id:"3",kind:"human",name:"Human",roleLabel:"Review",configRevision:3};
const task={id:"4",kind:"human-manual",title:"Verify",description:"",assignee:"3",assignmentRevision:5,dependencies:[],dependencyRevision:4,modifiedRevision:5,manualCompletedRevision:null,status:"ready-manual",blockedBy:[]};
const planned={...task,id:"5",kind:"planned-execution",title:"Plan only",assignee:null,status:"unassigned",dependencies:["4"],blockedBy:["4"]};
const dependent={...planned,status:"dependency-blocked"};
const catalog=(revision=5,tasks=[task,dependent])=>({workspaceId:"1",workspaceEpoch:"7",revision,members:[owner],tasks});
const scoped=(revision=5)=>({schema:1,workspaceId:"1",workspaceEpoch:"7",revision,capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}});
const active={...task,modifiedRevision:6,status:"manual-in-progress",manualStartedRevision:6};
const canceled={...active,modifiedRevision:7,status:"manual-canceled",manualCanceledRevision:7};
const scope=teamCatalogScope(enabled());

test("team setup requires feature capability and exact same-revision native readback, with no legacy call",async()=>{
  const calls=[];let value=disabledSetup;
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return value}});
  await assert.rejects(b.teamCatalogSetup({...base,capabilities:{...base.capabilities,teamSetup:false}}));assert.equal(calls.length,0);
  assert.deepEqual(await b.teamCatalogSetup(base),disabledSetup);
  for(const bad of [{...disabledSetup,revision:6},{...disabledSetup,runtimeEnabled:true},{...disabledSetup,teamStorage:true},
    {...enabledSetup,teamEnabled:true},{...disabledSetup,sessionKey:"never"}])assert.throws(()=>validateTeamSetup(bad,base));
  value=enabledSetup;assert.deepEqual(await b.teamCatalogSetup(enabled()),enabledSetup);
  for(const c of [{teamManualLifecycle:true},{teamSetup:"true"},{teamSetup:true,modelSetup:false},{teamSetup:true,teamCatalog:true}]){
    assert.throws(()=>validateSnapshot({...base,capabilities:{...base.capabilities,...c}}));
  }
  value=setupSuccess;
  assert.deepEqual(await b.enableTeamCatalog(base,disabledSetup),setupSuccess);
  assert.deepEqual(calls.at(-1),["enable_team_catalog",{expectedRevision:5}]);
  const count=calls.length;
  await assert.rejects(b.enableTeamCatalog(enabled(),enabledSetup));
  const runtime={...base,capabilities:{...base.capabilities,runtime:true}};
  await assert.rejects(b.enableTeamCatalog(runtime,{...disabledSetup,runtimeEnabled:true,bodyStorage:true}));
  await assert.rejects(b.enableTeamCatalog({...base,runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"queued",cancelRequested:false,resultState:"none"}]},disabledSetup));
  assert.equal(calls.length,count);
  value=setupDenied;assert.deepEqual(await b.enableTeamCatalog(base,disabledSetup),setupDenied);
  value={...setupDenied,teamStorage:true};await assert.rejects(b.enableTeamCatalog(base,disabledSetup));
});

test("manual lifecycle bridge checks global and scoped capabilities, exact CAS, all peers and local-only state",async()=>{
  const calls=[];let cap=scoped(),reply={requestId:"6",disposition:"committed",snapshot:catalog(6,[active,dependent])};
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_team_catalog_capabilities"?cap:reply}});
  const start={type:"start-human-task",taskId:"4",expectedTaskRevision:5};
  assert.deepEqual(await b.editTeamCatalog(enabled(),catalog(),start),reply);
  assert.deepEqual(calls,[["get_team_catalog_capabilities",{}],["edit_team_catalog",{scope,edit:start}]]);
  const old={...enabled(),capabilities:{...base.capabilities,teamSetup:false,teamCatalog:true}};
  await assert.rejects(b.editTeamCatalog(old,catalog(),start));assert.equal(calls.length,2);
  cap={...scoped(),capabilities:{teamCatalog:true,teamExecution:false,teamReview:false}};
  await assert.rejects(b.editTeamCatalog(enabled(),catalog(),start));assert.equal(calls.length,3);
  cap=scoped();
  for(const bad of [{...reply,snapshot:catalog(6,[{...active,title:"wrong"},dependent])},
    {...reply,snapshot:catalog(6,[active,{...dependent,title:"wrong"}])},
    {...reply,snapshot:catalog(6,[{...active,manualCompletedRevision:6,status:"manual-completed"},dependent])}]){
    reply=bad;await assert.rejects(b.editTeamCatalog(enabled(),catalog(),start));
  }
  assert.throws(()=>validateTeamCatalog(catalog(6,[active,dependent]),teamCatalogScope(enabled(6)),6));
  assert.throws(()=>teamEditPayload({type:"assign",taskId:"4",memberId:null},catalog(6,[active,dependent]),true));
  cap=scoped(6);reply={requestId:"7",disposition:"committed",snapshot:catalog(7,[canceled,dependent])};
  assert.deepEqual(await b.editTeamCatalog(enabled(6),catalog(6,[active,dependent]),{type:"cancel-human-task",taskId:"4"}),reply);
  const busy={...enabled(6),runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"queued",cancelRequested:false,resultState:"none"}]};
  const before=calls.length;await assert.rejects(b.editTeamCatalog(busy,catalog(6,[active,dependent]),{type:"cancel-human-task",taskId:"4"}));assert.equal(calls.length,before);
});

const source=readFileSync(new URL("./app.mjs",import.meta.url),"utf8");
function section(start,end){const a=source.indexOf(start),b=source.indexOf(end,a);assert.ok(a>=0&&b>a);return (start==="async function nativeOperation("?source.slice(source.indexOf("function waveConflict("),source.indexOf("async function readProviders(")):"")+source.slice(a,b)}
function fakeDOM(){
  const nodes=new Map();
  // The three real sibling nodes in the team view; emulate only actual
  // DOM order changes used by placeSetup, not CSS or viewport visibility.
  const teamOrder=["runs-heading","native-teams","team-setup"];
  function moveSibling(anchor,node,offset){
    const from=teamOrder.indexOf(node.id);assert.ok(from>=0);
    teamOrder.splice(from,1);const to=teamOrder.indexOf(anchor.id);assert.ok(to>=0);
    teamOrder.splice(to+offset,0,node.id);
  }
  let activeElement=null;
  function make(tag="div",text=""){
    let id="";
    const n={tag,textContent:text,children:[],style:{},hidden:false,disabled:false,value:"",
      append(...items){this.children.push(...items)},replaceChildren(){this.children=[]},
      contains(other){return !!other&&(other===this||this.children.some(c=>c.contains?.(other)))},
      setAttribute(){},focus(){activeElement=this},matches(q){return q===":disabled"&&this.disabled},
      get nextElementSibling(){const i=teamOrder.indexOf(id);return i>=0?nodes.get(teamOrder[i+1])??null:null},
      before(node){moveSibling(this,node,0)},after(node){moveSibling(this,node,1)},
      querySelector(q){const matches=node=>q.split(",").includes(node.tag);const stack=[...this.children];while(stack.length){const x=stack.shift();if(matches(x))return x;stack.push(...x.children)}return null}};
    Object.defineProperty(n,"id",{get:()=>id,set:v=>{id=v;nodes.set(v,n)}});
    return n;
  }
  return {make,get(id){if(!nodes.has(id)){const n=make();n.id=id}return nodes.get(id)},find:id=>nodes.get(id),
    document:{body:{},get activeElement(){return activeElement}}};
}
function workbench(scenario,initial=base){
  let snapshot=initial,catalogView=catalog(),setup=initial.capabilities.teamCatalog?enabledSetup:
    {...disabledSetup,bodyStorage:initial.capabilities.runtime===true,runtimeEnabled:initial.capabilities.runtime===true};
  let enables=0,edits=0;
  const calls=[],dom=fakeDOM(),notices=[];
  function rev(r){snapshot=enabled(r);setup={...enabledSetup,revision:r}}
  const bridge=createBridge({invoke:async(c,p)=>{
    calls.push([c,p]);
    if(c==="get_snapshot")return snapshot;
    if(c==="get_team_catalog_setup")return setup;
    if(c==="enable_team_catalog"){
      enables++;assert.deepEqual(p,{expectedRevision:5});
      if(scenario==="denied")return setupDenied;
      if(scenario==="lost-setup")throw Error("synthetic unknown");
      snapshot=enabled();setup=enabledSetup;
      return setupSuccess;
    }
    if(c==="get_team_catalog_capabilities")return scoped(snapshot.revision);
    if(c==="read_team_catalog"){assert.equal(p.expectedRevision,snapshot.revision);return catalogView}
    if(c==="edit_team_catalog"){
      edits++;
      assert.equal(p.scope.expectedRevision,snapshot.revision);
      assert.equal(p.edit.expectedTaskRevision,snapshot.revision);
      assert.equal(p.edit.taskId,"4");
      if(scenario==="lost-edit")throw Error("synthetic unknown");
      if(p.edit.type==="start-human-task"){rev(6);catalogView=catalog(6,[active,dependent])}
      else if(p.edit.type==="cancel-human-task"){rev(7);catalogView=catalog(7,[canceled,dependent])}
      else throw Error("unexpected edit");
      return {requestId:String(snapshot.revision),disposition:"committed",snapshot:catalogView};
    }
    throw Error("unexpected command");
  }});
  const context={snapshot:initial,bridge,bridgeBusy:false,bridgeUncertain:false,view:"team",providers:{sessionUncertain:false},transcriptView:null,
    $:id=>dom.get(id),el:(tag,text)=>dom.make(tag,text??""),teamCatalogScope,teamCatalogIndex,teamEditPayload,teamActionScope,manualTaskMutable,
    document:dom.document,notify:text=>notices.push(text),
    async readProviders(next){assert.equal(next.capabilities.teamCatalog,true);
      context.providers={runtimeEnabled:false,transcriptBody:true,sessionUncertain:false};}};
  vm.createContext(context);
  vm.runInContext(section("async function nativeOperation(","function mutateNative(")+section("function createTeamCatalogView(){",'$("open-nav")')+
    "\nconst fixtureTeam=createTeamCatalogView();function renderNative(){fixtureTeam.update()}renderNative();",context);
  async function setupRead(){await dom.get("team-setup-refresh").onclick()}
  async function enable(){await dom.get("team-setup-enable").onclick()}
  async function read(){await dom.get("catalog-refresh").onclick()}
  async function transition(type){dom.get("catalog-"+type+"-4").onclick();const editor=dom.get("catalog-editor");
    assert.ok(editor.children.length);await editor.children[0].onsubmit({preventDefault(){}})}
  return {dom,context,calls,counts:()=>[enables,edits],setupRead,enable,read,transition,notices};
}

test("actual native team setup renderer requires explicit read then enable; denied/unknown never retry automatically",async()=>{
  for(const scenario of ["success","denied","lost-setup"]){
    const w=workbench(scenario),button=w.dom.get("team-setup-enable");
    assert.equal(w.dom.get("team-setup").hidden,false);assert.equal(button.hidden,true);
    assert.equal(w.dom.get("team-setup").nextElementSibling.id,"runs-heading");
    await w.enable();assert.deepEqual(w.counts(),[0,0]);
    await w.setupRead();assert.equal(button.hidden,false);assert.equal(button.disabled,false);
    await w.enable();assert.deepEqual(w.counts(),[1,0]);
    if(scenario==="success"){
      assert.equal(button.hidden,true);assert.match(w.dom.get("team-setup-status").textContent,/已启用/);
      assert.equal(w.dom.get("team-catalog").hidden,false);
      assert.equal(w.dom.get("native-teams").nextElementSibling.id,"team-setup");
    }else if(scenario==="denied"){
      assert.equal(button.hidden,false);assert.match(w.dom.get("team-setup-status").textContent,/未批准/);
      assert.equal(w.dom.get("team-setup").nextElementSibling.id,"runs-heading");
    }else{
      await w.setupRead();assert.equal(button.disabled,true);
      assert.match(w.dom.get("team-setup-status").textContent,/重启应用/);
      await w.enable();assert.deepEqual(w.counts(),[1,0]);
    }
  }
  const legacy=workbench("success",{...base,capabilities:{runtime:false,teams:true}});
  assert.equal(legacy.dom.get("team-setup").hidden,true);
  assert.equal(legacy.dom.get("native-teams").nextElementSibling.id,"team-setup");
  await legacy.setupRead();await legacy.enable();assert.deepEqual(legacy.calls,[]);
});

test("actual human lifecycle renderer commits only after native readback; canceled dependencies remain blocked, no agent launch",async()=>{
  const w=workbench("success",enabled());await w.read();
  assert.equal(w.dom.get("catalog-start-human-task-4").disabled,false);
  assert.equal(w.dom.find("catalog-start-human-task-5"),undefined);
  await w.transition("start-human-task");assert.deepEqual(w.counts(),[0,1]);
  assert.equal(w.dom.get("catalog-edit-task-4").disabled,true);
  assert.equal(w.dom.get("catalog-cancel-human-task-4").disabled,false);
  await w.transition("cancel-human-task");assert.deepEqual(w.counts(),[0,2]);
  const board=w.dom.get("catalog-board");
  const texts=[];function walk(n){texts.push(n.textContent);for(const c of n.children)walk(c)}walk(board);
  assert.ok(texts.some(t=>t.includes("人工已取消")));
  assert.ok(texts.some(t=>t.includes("等待依赖")));
  assert.ok(!w.calls.some(([c])=>["queue_run","send_model_message","activate_provider_profile"].includes(c)));
  assert.equal(w.dom.get("catalog-edit-task-4").disabled,true);
});

test("unknown lifecycle edit sticks read-only across refresh and explicit reconcile, with no duplicate or fake success",async()=>{
  const w=workbench("lost-edit",enabled());await w.read();await w.transition("start-human-task");
  assert.deepEqual(w.counts(),[0,1]);
  assert.match(w.dom.get("catalog-status").textContent,/尚未确认/);
  await w.read();assert.equal(w.dom.get("catalog-reconcile").hidden,false);
  w.dom.get("catalog-reconcile").onclick();
  assert.equal(w.dom.get("catalog-start-human-task-4").disabled,true);
  assert.match(w.dom.get("catalog-status").textContent,/重启应用/);
  w.dom.get("catalog-start-human-task-4").onclick();
  assert.deepEqual(w.counts(),[0,1]);
  assert.ok(!w.calls.some(([c])=>c==="queue_run"||c==="send_model_message"));
});

test("runtime-first and durable tasks preserve team setup as read-only, no automatic model shutdown",async()=>{
  const runtime={...base,capabilities:{...base.capabilities,runtime:true}};
  const busy={...base,runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"queued",cancelRequested:false,resultState:"none"}]};
  for(const [s,word] of [[runtime,/先启用团队/],[busy,/未结束/]]){
    const w=workbench("success",s);await w.setupRead();
    assert.equal(w.dom.get("team-setup-enable").hidden,false);
    assert.equal(w.dom.get("team-setup-enable").disabled,true);
    assert.match(w.dom.get("team-setup-status").textContent,word);
    await w.enable();assert.deepEqual(w.counts(),[0,0]);
    assert.ok(!w.calls.some(([c])=>c==="forget_provider_credential"||c==="enable_team_catalog"||c==="send_model_message"));
  }
});

test("new pure lifecycle module is in explicit native and browser frontend asset manifests",()=>{
  const config=JSON.parse(readFileSync(new URL("./src-tauri/tauri.conf.json",import.meta.url),"utf8"));
  assert.deepEqual(config.build.frontendDist,["../index.html","../styles.css","../pixh.png","../app.mjs","../bridge.mjs","../state.mjs","../team-manual-lifecycle.mjs","../markdown.mjs"]);
  const smoke=readFileSync(new URL("./browser-smoke.mjs",import.meta.url),"utf8");
  assert.ok(smoke.includes('["/team-manual-lifecycle.mjs","team-manual-lifecycle.mjs"]'));
  assert.ok(smoke.includes('["/markdown.mjs","markdown.mjs"]'));
});
