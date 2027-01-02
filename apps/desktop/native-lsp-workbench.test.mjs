import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,nativeLspScope,validateNativeLspStatus} from "./bridge.mjs";
const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Fixture"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false,nativeLsp:true}};
const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:8};
const idle={phase:"idle",sessionId:null,workspaceId:null,workspaceEpoch:null,revision:null,document:null,hoverSupported:false};
const active={phase:"active",sessionId:"4",workspaceId:"1",workspaceEpoch:"7",revision:8,document:null,hoverSupported:true};
const doc={...active,phase:"document_ready",document:"src/fixture.rs"};
test("LSP explicit native capability, status exact scope and relative display-only document",async()=>{
  assert.deepEqual(nativeLspScope(validateSnapshot(s)),scope);
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,nativeLsp:"true"}}));
  assert.deepEqual(validateNativeLspStatus(idle,s),idle);
  assert.deepEqual(validateNativeLspStatus({...idle,phase:"unknown"},s),{...idle,phase:"unknown"});
  assert.deepEqual(validateNativeLspStatus(idle,{...s,selectedWorkspaceId:null}),idle);
  assert.deepEqual(validateNativeLspStatus(doc,s),doc);
  assert.deepEqual(validateNativeLspStatus({...doc,document:null,hoverSupported:false},s),{...doc,document:null,hoverSupported:false});
  for(const bad of [{...idle,sessionId:"4"},{...doc,revision:9},{...doc,workspaceEpoch:"8"},{...doc,sessionId:"04"},{...doc,document:"/absolute.rs"},
    {...doc,document:"../secret.rs"},{...doc,document:"src/../secret.rs"},{...doc,document:"x".repeat(1025)},{...doc,document:"a\u202eb"},{...doc,path:"/raw"},{...doc,phase:"querying"}])
    assert.throws(()=>validateNativeLspStatus(bad,s));
  let calls=0;const b=createBridge({invoke:async()=>{calls++;return idle}});
  await assert.rejects(b.nativeLspStatus({...s,capabilities:{...s.capabilities,nativeLsp:false}}));
  await assert.rejects(b.startNativeLsp({...s,selectedWorkspaceId:null},idle));assert.equal(calls,0);
});
test("LSP exact native start/document/hover and stop original fence; never renderer path or approval",async()=>{
  let reply=idle;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.nativeLspStatus(s),idle);
  reply=active;assert.deepEqual(await b.startNativeLsp(s,idle),active);
  assert.deepEqual(calls.at(-1),["start_native_lsp",scope]);
  reply=doc;assert.deepEqual(await b.chooseNativeLspDocument(s,active),doc);
  assert.deepEqual(calls.at(-1),["choose_native_lsp_document",{sessionId:"4",...scope}]);
  const hover={sessionId:"4",workspaceId:"1",workspaceEpoch:"7",revision:8,line:0,character:2,text:"<b>literal</b>"};
  reply=hover;assert.deepEqual(await b.queryNativeLspHover(s,doc,0,2),hover);
  assert.deepEqual(calls.at(-1),["query_native_lsp_hover",{sessionId:"4",...scope,line:0,character:2}]);
  for(const bad of [{...hover,line:1},{...hover,sessionId:"5"},{...hover,revision:9},{...hover,text:"x".repeat(32769)},{...hover,path:"raw"}]){
    reply=bad;await assert.rejects(b.queryNativeLspHover(s,doc,0,2));
  }
  const before=calls.length;
  for(const position of [[-1,0],[0,2147483648],[0,1.5]])await assert.rejects(b.queryNativeLspHover(s,doc,...position));
  await assert.rejects(b.queryNativeLspHover(s,{...doc,hoverSupported:false},0,0));assert.equal(calls.length,before);
  const stop={phase:"idle",stoppedSessionId:"4",workspaceId:"1",workspaceEpoch:"7",revision:8,cleanupConfirmed:true};
  reply=stop;assert.deepEqual(await b.stopNativeLsp({...s,revision:9},s,doc),stop);
  assert.deepEqual(calls.at(-1),["stop_native_lsp",{sessionId:"4",...scope}]); // old fence, not revision 9
  for(const bad of [{...stop,revision:9},{...stop,cleanupConfirmed:false},{...stop,stoppedSessionId:"5"}]){reply=bad;await assert.rejects(b.stopNativeLsp(s,s,doc))}
});
