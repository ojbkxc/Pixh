import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import vm from "node:vm";
import {createWorkspace,appendLocalNote,validateWorkspace,writeLocal} from "./state.mjs";

const app=readFileSync(new URL("./app.mjs",import.meta.url),"utf8");
const start=app.indexOf("function commit(next) {");
const end=app.indexOf("\n}\n\nfunction el(",start);
assert.ok(start>=0&&end>start,"find the actual local commit handler");
const handler=app.slice(start,end+2);

function exercise({readable=true,failWrite=false,failRender=false,failNotify=false,invalid=false}={}){
  const prior=createWorkspace(),ids=["fixture-conversation","fixture-message"];
  const next=invalid?{...prior,schema:0}:appendLocalNote(prior,"Synthetic browser note",()=>ids.shift(),()=>"2026-12-31T00:00:00Z");
  let stored=JSON.stringify(prior),writes=0,renders=0;
  const notifications=[];
  // Use the real state validator and persistence helper with only a synthetic
  // storage fixture. Execute the actual app commit handler, not a new copy.
  const scope={state:prior,readable,key:"fixture-workspace",
    validateWorkspace,writeLocal,
    localStorage:{setItem(key,value){
      assert.equal(key,"fixture-workspace");writes++;
      if(failWrite)throw Error("synthetic quota failure");
      stored=value;
    }},
    render(){renders++;if(failRender)throw Error("synthetic renderer failure")},
    notify(message){notifications.push(message);if(failNotify)throw Error("synthetic notice failure")}};
  vm.createContext(scope);
  const accepted=vm.runInContext(handler+"\ncommit",scope)(next);
  return {accepted,prior,next,state:scope.state,stored,writes,renders,notifications};
}

test("a durable local commit remains successful when presentation fails",()=>{
  const r=exercise({failRender:true});
  assert.equal(r.accepted,true);
  assert.equal(r.state,r.next);
  assert.equal(r.writes,1);
  assert.equal(r.renders,1);
  assert.deepEqual(JSON.parse(r.stored),r.next);
  assert.deepEqual(r.notifications,["已保存到本地，但界面刷新失败。请重新打开工作区核对，不要重复提交。"]);
});
test("local write refusal and invalid state remain unchanged and do not render",()=>{
  for(const opts of [{failWrite:true},{invalid:true}]){
    const r=exercise(opts);
    assert.equal(r.accepted,false);
    assert.equal(r.state,r.prior);
    assert.equal(r.writes,opts.invalid?0:1);
    assert.equal(r.renders,0);
    assert.deepEqual(JSON.parse(r.stored),r.prior);
    assert.deepEqual(r.notifications,["保存失败，未改变原有记录。请释放浏览器空间或导出。"]);
  }
});
test("unreadable fallback memory commit does not claim persistence on renderer failure",()=>{
  const r=exercise({readable:false,failRender:true});
  assert.equal(r.accepted,true);
  assert.equal(r.state,r.next);
  assert.equal(r.writes,0);
  assert.equal(r.renders,1);
  assert.deepEqual(JSON.parse(r.stored),r.prior);
  assert.deepEqual(r.notifications,["仅在内存中修改，界面刷新失败，尚未持久化。请先导出，不要重复提交。"]);
});
test("normal durable and memory-only commit confirmations remain truthful",()=>{
  for(const readable of [true,false]){
    const r=exercise({readable});
    assert.equal(r.accepted,true);
    assert.equal(r.state,r.next);
    assert.equal(r.writes,readable?1:0);
    assert.equal(r.renders,1);
    assert.deepEqual(JSON.parse(r.stored),readable?r.next:r.prior);
    assert.deepEqual(r.notifications,[readable?"已保存到本地。":"仅在内存中修改，尚未持久化。"]);
  }
});

test("notice failure never changes the actual persistence outcome",()=>{
  for(const failRender of [false,true]){
    const r=exercise({failNotify:true,failRender});
    assert.equal(r.accepted,true);
    assert.equal(r.state,r.next);
    assert.equal(r.writes,1);
    assert.deepEqual(JSON.parse(r.stored),r.next);
  }
  const r=exercise({failWrite:true,failNotify:true});
  assert.equal(r.accepted,false);
  assert.equal(r.state,r.prior);
  assert.deepEqual(JSON.parse(r.stored),r.prior);
});

test("actual local composer clears its submitted draft after a committed render failure",()=>{
  const composerStart=app.indexOf('$("composer").onsubmit = (e) => {');
  const composerEnd=app.indexOf("\n};",composerStart);
  assert.ok(composerStart>=0&&composerEnd>composerStart,"find the actual composer handler");
  const composer=app.slice(composerStart,composerEnd+3);
  const prior=createWorkspace(),ids=["fixture-conversation","fixture-message"];
  const form={},prompt={value:"Synthetic one-time note",style:{height:"42px"},focus(){}};
  let stored=JSON.stringify(prior),writes=0;
  const notifications=[];
  const scope={state:prior,readable:true,key:"fixture-workspace",validateWorkspace,writeLocal,
    appendLocalNote:(state,text)=>appendLocalNote(state,text,()=>ids.shift(),()=>"2026-12-31T00:00:00Z"),
    localStorage:{setItem(_,value){writes++;stored=value}},
    render(){throw Error("synthetic renderer failure")},
    notify(message){notifications.push(message)},
    $:id=>({composer:form,prompt,messages:{lastElementChild:null}}[id])};
  vm.createContext(scope);
  vm.runInContext(handler+"\n"+composer,scope);
  const submit=()=>form.onsubmit({preventDefault(){}});
  submit();
  assert.equal(writes,1);
  assert.equal(prompt.value,"");
  assert.equal(prompt.style.height,"");
  assert.equal(scope.state.conversations[0].messages.length,1);
  assert.deepEqual(JSON.parse(stored),scope.state);
  assert.match(notifications[0],/已保存到本地/);
  submit(); // blank draft cannot repeat the already committed note
  assert.equal(writes,1);
  assert.equal(scope.state.conversations[0].messages.length,1);
});
