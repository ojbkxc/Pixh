import test from "node:test";
import assert from "node:assert/strict";
import {manualLifecycleProjection,manualLifecycleStatus,manualTaskMutable,manualTransitionPayload,manualTransitionReceiptMatches} from "./team-manual-lifecycle.mjs";
const ready={id:"4",kind:"human-manual",title:"Review",description:"",assignee:"3",assignmentRevision:5,dependencies:[],dependencyRevision:4,modifiedRevision:5,manualCompletedRevision:null,status:"ready-manual",blockedBy:[]};
const active={...ready,modifiedRevision:6,status:"manual-in-progress",manualStartedRevision:6};
const canceled={...active,modifiedRevision:7,status:"manual-canceled",manualCanceledRevision:7};
const view=(revision,tasks)=>({workspaceId:"1",workspaceEpoch:"1",revision,members:[{id:"3",kind:"human",configRevision:3}],tasks});
const planned={...ready,id:"5",kind:"planned-execution",assignee:null,status:"unassigned",assignmentRevision:5,dependencyRevision:5};
test("legacy fields stay absent; extension requires explicit native capability and exact revisions",()=>{
  assert.deepEqual(manualLifecycleProjection(ready,false,5),{});
  assert.equal(manualLifecycleStatus(ready,[]),"ready-manual");
  assert.deepEqual(manualLifecycleProjection(active,true,6),{manualStartedRevision:6});
  assert.deepEqual(manualLifecycleProjection(canceled,true,7),{manualStartedRevision:6,manualCanceledRevision:7});
  assert.throws(()=>manualLifecycleProjection(active,false,6));
  for(const bad of [{...active,kind:"planned-execution"},{...active,manualStartedRevision:null},
                    {...active,manualStartedRevision:5},{...active,manualStartedRevision:7},
                    {...active,modifiedRevision:7},{...active,assignee:null},
                    {...canceled,manualCanceledRevision:6},{...canceled,manualCompletedRevision:7},
                    {...canceled,manualStartedRevision:7}])
    assert.throws(()=>manualLifecycleProjection(bad,true,7));
  const complete={...active,modifiedRevision:7,manualCompletedRevision:7,status:"manual-completed"};
  assert.deepEqual(manualLifecycleProjection(complete,true,7),{manualStartedRevision:6});
  assert.equal(manualLifecycleStatus(complete,[]),"manual-completed");
});
test("start/cancel are only local human tracking; canceled dependency stays blocked",()=>{
  assert.equal(manualLifecycleStatus(active,[]),"manual-in-progress");
  assert.equal(manualLifecycleStatus(canceled,[]),"manual-canceled");
  const waiting={...ready,dependencies:["2"],blockedBy:["2"],status:"dependency-blocked",assignee:null};
  const canceledWaiting={...waiting,modifiedRevision:6,manualCanceledRevision:6,status:"manual-canceled"};
  assert.deepEqual(manualLifecycleProjection(canceledWaiting,true,6),{manualCanceledRevision:6});
  assert.throws(()=>manualLifecycleProjection({...canceledWaiting,assignmentRevision:6},true,6));
  assert.throws(()=>manualLifecycleProjection({...canceledWaiting,dependencyRevision:6},true,6));
  assert.equal(manualLifecycleStatus(canceledWaiting,["2"]),"manual-canceled");
  assert.equal(manualLifecycleStatus({...ready,dependencies:["4"],blockedBy:["4"]},["4"]),"dependency-blocked");
  assert.throws(()=>manualLifecycleStatus(active,["2"]));
  assert.equal(manualTaskMutable(ready),true);
  assert.equal(manualTaskMutable(active),false);
  assert.equal(manualTaskMutable(canceled),false);
});
test("exact CAS payload uses current revised task, no renderer authority or automatic resend",()=>{
  assert.deepEqual(manualTransitionPayload({type:"start-human-task",taskId:"4"},ready,true),
                   {type:"start-human-task",taskId:"4",expectedTaskRevision:5});
  assert.deepEqual(manualTransitionPayload({type:"cancel-human-task",taskId:"4"},active,true),
                   {type:"cancel-human-task",taskId:"4",expectedTaskRevision:6});
  for(const [edit,task,enabled] of [
    [{type:"start-human-task",taskId:"4"},ready,false],
    [{type:"start-human-task",taskId:"4"},active,true],
    [{type:"start-human-task",taskId:"4",expectedTaskRevision:4},ready,true],
    [{type:"start-human-task",taskId:"4",confirmed:true},ready,true],
    [{type:"cancel-human-task",taskId:"5"},planned,true],
    [{type:"cancel-human-task",taskId:"4"},canceled,true],
    [{type:"cancel-human-task",taskId:"4",remoteStopped:true},active,true]])
    assert.throws(()=>manualTransitionPayload(edit,task,enabled));
});
test("commit response must describe exactly one local task transition and preserve peers",()=>{
  const start=manualTransitionPayload({type:"start-human-task",taskId:"4"},ready,true);
  const old=view(5,[ready,planned]),next=view(6,[active,planned]);
  assert.equal(manualTransitionReceiptMatches(old,next,start,"committed",true),true);
  assert.equal(manualTransitionReceiptMatches(old,next,start,"committed",false),false);
  assert.equal(manualTransitionReceiptMatches(old,next,start,"no-change",true),false);
  for(const bad of [{...next,workspaceEpoch:"2"},{...next,revision:7},
                    view(6,[{...active,title:"changed"},planned]),
                    view(6,[active,{...planned,title:"changed"}]),
                    view(6,[{...active,status:"manual-completed",manualCompletedRevision:6},planned])])
    assert.equal(manualTransitionReceiptMatches(old,bad,start,"committed",true),false);
  const cancel=manualTransitionPayload({type:"cancel-human-task",taskId:"4"},active,true);
  assert.equal(manualTransitionReceiptMatches(next,view(7,[canceled,planned]),cancel,"committed",true),true);
});
