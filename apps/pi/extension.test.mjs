import {test} from "node:test";
import assert from "node:assert/strict";
import {openPixh} from "./extension.mjs";

async function fixture(t){
  const sent = [];
  const manager = {getSessionId:()=>"s",getLeafId:()=>"a",getBranch:()=>[
    {type:"message",message:{role:"assistant",content:[{type:"thinking",thinking:"private"},{type:"text",text:"ok"}]}},
    {type:"message",message:{role:"toolResult",toolName:"read",content:"private"}}
  ]};
  const ctx = {sessionManager:manager,model:{id:"m",provider:"p"},isIdle:()=>true,
    hasPendingMessages:()=>false,ui:{confirm:async()=>true},abort:()=>sent.push("stop")};
  const host = await openPixh({getActiveTools:()=>["read"],sendUserMessage:(...args)=>sent.push(args)},ctx);
  t.after(()=>host.close());
  const url = new URL(host.url);
  function post(action="read",expected,headers={}){
    return fetch(url.origin+"/session",{method:"POST",headers:{Origin:url.origin,
      Authorization:"Bearer "+url.hash.slice(1),"Content-Type":"application/json",...headers},
      body:JSON.stringify({action,text:"/not-a-command",expected})});
  }
  const state = await (await post()).json();
  return {post,ctx,manager,sent,state};
}
test("loopback requires matching origin and capability and hides private data",async t=>{
  const {post,state} = await fixture(t);
  assert.equal((await post("read",null,{Origin:"https://invalid.example"})).status,403);
  assert.equal((await post("read",null,{Authorization:""})).status,403);
  assert.equal(state.rows[0].text,"ok");
  assert.ok(!JSON.stringify(state).includes("private"));
});
test("terminal denial, changed branch and replay never send",async t=>{
  const {ctx,post,state,manager,sent} = await fixture(t);
  ctx.ui.confirm = async()=>false;
  assert.equal((await post("send",state.revision)).status,403);
  ctx.ui.confirm = async()=>{manager.getLeafId=()=>"b";return true};
  assert.equal((await post("send",state.revision)).status,409);
  assert.deepEqual(sent,[]);
  const next = await (await post()).json();
  assert.equal((await post("send",next.revision)).status,200);
  assert.equal((await post("send",next.revision)).status,409);
  assert.deepEqual(sent,[[[{type:"text",text:"/not-a-command"}],{expandPromptTemplates:false}]]);
  ctx.isIdle = ()=>false;
  const busy = await (await post()).json();
  assert.equal((await post("stop",busy.revision)).status,200);
  assert.equal(sent.at(-1),"stop");
});
