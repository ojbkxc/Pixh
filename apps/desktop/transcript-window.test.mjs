import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validateTranscriptWindow} from "./bridge.mjs";
const s={schema:1,revision:10010,workspaces:[{id:"1",workspaceEpoch:"7",title:"Long"}],selectedWorkspaceId:"1",runs:[],
  capabilities:{runtime:true,teams:true,transcript:true,modelSetup:true,transcriptWindow:true}};
const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:10010};
const user=(n)=>({id:String(n),revision:n,role:"user",replyTo:null,text:"row "+n});
const assistant={id:"10004",revision:10004,role:"assistant",replyTo:"3",text:"Actual older reply"};
const latest={workspaceId:"1",workspaceEpoch:"7",revision:10010,entries:[assistant,user(10005)],previousBeforeRevision:10004,
  tail:{id:"10005",revision:10005},priorUserRefs:[{id:"3",revision:3}]};
test("latest window capability and exact tail/witness identity, not global revision or prior bodies",async()=>{
  assert.equal(validateSnapshot(s).capabilities.transcriptWindow,true);
  for(const cap of [{...s.capabilities,transcript:false},{...s.capabilities,modelSetup:false},{...s.capabilities,transcriptWindow:"true"}])
    assert.throws(()=>validateSnapshot({...s,capabilities:cap}));
  assert.deepEqual(validateTranscriptWindow(latest,s,null,2,true),latest);
  let response=latest;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  await assert.rejects(b.readTranscriptWindow({...s,capabilities:{...s.capabilities,transcriptWindow:false}},null,2,true));
  for(const before of [undefined,0,-1,10011])await assert.rejects(b.readTranscriptWindow(s,before,2,true));
  assert.equal(calls.length,0);
  assert.deepEqual(await b.readTranscriptWindow(s,null,2,true),latest);
  assert.deepEqual(calls.at(-1),["read_transcript_window",{...scope,beforeRevision:null,limit:2}]);
  for(const bad of [{...latest,revision:10009},{...latest,workspaceEpoch:"8"},{...latest,tail:{...latest.tail,revision:10010}},
    {...latest,tail:null},{...latest,priorUserRefs:[]},{...latest,priorUserRefs:[{id:"3",revision:10004}]},
    {...latest,priorUserRefs:[{id:"3",revision:3,text:"must not return"}]},{...latest,priorUserRefs:[...latest.priorUserRefs,{id:"2",revision:2}]},
    {...latest,entries:[assistant,{...user(10005),id:"3"}]},{...latest,previousBeforeRevision:10005},
    {...latest,entries:[{...assistant,text:"x".repeat(262145)},user(10005)]}])assert.throws(()=>validateTranscriptWindow(bad,s,null,2,true));
});
test("older exclusive page and exact byte bound, no cursor or tail fabrication",async()=>{
  const older={...latest,entries:[user(10002),user(10003)],previousBeforeRevision:10002,priorUserRefs:[]};
  assert.deepEqual(validateTranscriptWindow(older,s,10004,2,true),older);
  for(const bad of [{...older,entries:[user(10003),user(10004)]},{...older,tail:{id:"10003",revision:10003}},
    {...older,tail:null},{...older,previousBeforeRevision:10003},{...older,entries:[user(10003)],previousBeforeRevision:10003}])
    assert.throws(()=>validateTranscriptWindow(bad,s,10004,2,true));
  const empty={...latest,entries:[],priorUserRefs:[],previousBeforeRevision:null,tail:null};
  assert.deepEqual(validateTranscriptWindow(empty,s,null,100,true),empty);
  assert.throws(()=>validateTranscriptWindow({...empty,tail:latest.tail},s,null,100,true));
  const entries=Array.from({length:17},(_,i)=>({...user(i+1),text:"x".repeat(65536)}));
  assert.throws(()=>validateTranscriptWindow({...empty,entries,tail:{id:"17",revision:17}},s,null,100,true));
});
