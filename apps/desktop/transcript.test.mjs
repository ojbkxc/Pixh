import test from "node:test";import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validateTranscriptPage,validateTranscriptReceipt,transcriptText,transcriptTextBytes,transcriptScope} from "./bridge.mjs";
const base={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Research"},{id:"2",workspaceEpoch:"9",title:"Other"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:true,transcript:true}};
const one={id:"3",revision:2,role:"user",replyTo:null,text:"  hello 😀  "},two={id:"4",revision:4,role:"assistant",replyTo:"3",text:"confirmed"};
const page=(entries,nextAfterRevision=null)=>({workspaceId:"1",workspaceEpoch:"7",revision:5,entries,nextAfterRevision});
test("transcript text preserves exact Unicode and whitespace, rejects over-bound or invalid input",()=>{
 assert.equal(transcriptText("  你好\n "),"  你好\n ");assert.equal(transcriptTextBytes("😀".repeat(500)),2000);assert.equal(transcriptText("\uFEFF"),"\uFEFF");
 for(const x of ["😀".repeat(501)," ","\u0085","\0","\uD800",null])assert.throws(()=>transcriptText(x));
 assert.equal(transcriptScope({...base,capabilities:{runtime:false,teams:true}}),null);
 assert.throws(()=>validateSnapshot({...base,capabilities:{...base.capabilities,transcript:"true"}}));
});
test("pinned page validates scope, cursor, revisions, identities and prior replies",()=>{
 assert.deepEqual(validateTranscriptPage(page([one],2),base,0,1).entries,[one]);
 assert.deepEqual(validateTranscriptPage(page([two]),base,2,1,[one]).entries,[two]);
 for(const bad of [
  {...page([one]),workspaceEpoch:"8"}, {...page([one]),revision:4},page([one],3),page([],2),
  page([{...one,id:"03"}]),page([two]),page([one,{...two,id:"3"}]),page([one,{...two,revision:1}]),page([one,{...two,replyTo:"99"}]),page([one,{...two,text:"\0"}])
 ])assert.throws(()=>validateTranscriptPage(bad,base,0,2));
 assert.throws(()=>validateTranscriptPage(page([two]),base,2,1,[]));
});
test("append invokes only exact selected scope and body, requires authoritative receipt and no resend",async()=>{
 let calls=[],receipt={workspaceId:"1",workspaceEpoch:"7",messageId:"6",revision:6};
 const b=createBridge({invoke:async(command,payload)=>{calls.push({command,payload});return receipt}});
 assert.deepEqual(await b.appendUserMessage(base,"  exact text "),receipt);
 assert.deepEqual(calls,[{command:"append_user_message",payload:{workspaceId:"1",workspaceEpoch:"7",expectedRevision:5,text:"  exact text "}}]);
 calls=[];await assert.rejects(b.appendUserMessage({...base,capabilities:{runtime:false,teams:true}},"not sent"));assert.equal(calls.length,0);
 for(const bad of [{...receipt,revision:5},{...receipt,messageId:"0"},{...receipt,workspaceEpoch:"9"}])assert.throws(()=>validateTranscriptReceipt(bad,base));
 let count=0;const fail=createBridge({invoke:async()=>{count++;throw Error("unknown")}});await assert.rejects(fail.appendUserMessage(base,"not repeated"));assert.equal(count,1);
});
test("read command carries exact pinned cursor and bounded limit, no call without capability",async()=>{
 let calls=[];const b=createBridge({invoke:async(command,payload)=>{calls.push({command,payload});return page([two])}});
 assert.deepEqual((await b.readTranscript(base,2,1,[one])).entries,[two]);
 assert.deepEqual(calls,[{command:"read_transcript",payload:{workspaceId:"1",workspaceEpoch:"7",expectedRevision:5,afterRevision:2,limit:1}}]);
 calls=[];await assert.rejects(b.readTranscript({...base,selectedWorkspaceId:null}));assert.equal(calls.length,0);
});