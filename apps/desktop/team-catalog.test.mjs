import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,teamCatalogScope,validateTeamCatalog,teamCatalogIndex,teamEditPayload,validateTeamReceipt} from "./bridge.mjs";
const host={schema:1,revision:4,workspaces:[{id:"1",workspaceEpoch:"7",title:"Desk"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false,teamCatalog:true}};
const scope=teamCatalogScope(host);
const member={id:"3",kind:"agent-seat",name:"Dev",roleLabel:"Planned",configRevision:3};
const task={id:"4",kind:"planned-execution",title:"Build",description:"",assignee:null,assignmentRevision:4,dependencies:[],dependencyRevision:4,modifiedRevision:4,manualCompletedRevision:null,status:"unassigned",blockedBy:[]};
const view={workspaceId:"1",workspaceEpoch:"7",revision:4,members:[member],tasks:[task]};
const capabilities={schema:1,workspaceId:"1",workspaceEpoch:"7",revision:4,capabilities:{teamCatalog:true,teamExecution:false,teamReview:false}};
test("explicit independent team capability, scope, and no ordinary IPC",async()=>{
  let calls=[];const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_team_catalog_capabilities"?capabilities:view}});
  const ordinary={...host,capabilities:{runtime:false,teams:true}};
  await assert.rejects(b.readTeamCatalog(ordinary));assert.equal(calls.length,0);
  assert.throws(()=>validateSnapshot({...host,capabilities:{...host.capabilities,teamCatalog:"true"}}));
  assert.deepEqual(await b.readTeamCatalog(host),view);
  assert.deepEqual(calls,[["get_team_catalog_capabilities",{}],["read_team_catalog",scope]]);
  const wrong=createBridge({invoke:async()=>({...capabilities,workspaceEpoch:"8"})});await assert.rejects(wrong.readTeamCatalog(host));
  const unsafe=createBridge({invoke:async()=>({...capabilities,capabilities:{...capabilities.capabilities,teamExecution:true}})});await assert.rejects(unsafe.readTeamCatalog(host));
});
test("validate durable catalog graph, resource revisions, kinds and truthful status",()=>{
  assert.deepEqual(validateTeamCatalog(view,scope),view);
  for(const t of [{...task,status:"running"},{...task,id:"03"},{...task,assignmentRevision:5},{...task,dependencies:["4"],blockedBy:["4"],status:"dependency-blocked"},{...task,assignee:"3",status:"unassigned"},{...task,manualCompletedRevision:4,status:"manual-completed"}])assert.throws(()=>validateTeamCatalog({...view,tasks:[t]},scope));
  const cyclic={...view,tasks:[{...task,dependencies:["5"],blockedBy:["5"],status:"dependency-blocked"},{...task,id:"5",dependencies:["4"],blockedBy:["4"],status:"dependency-blocked"}]};
  assert.throws(()=>validateTeamCatalog(cyclic,scope));
  assert.throws(()=>teamEditPayload({type:"complete-human-task",taskId:"4"},view));
  assert.throws(()=>teamEditPayload({type:"assign",taskId:"4"},view));
  assert.throws(()=>teamEditPayload({type:"set-dependencies",taskId:"4",dependencies:["4"]},view));
});
test("exact scoped assignment, actual receipt, unknown never retried",async()=>{
  const edit={type:"assign",taskId:"4",memberId:"3"};
  const changed={...view,revision:5,tasks:[{...task,assignee:"3",assignmentRevision:5,modifiedRevision:5,status:"execution-prerequisites-met"}]};
  const receipt={requestId:"8",disposition:"committed",snapshot:changed},calls=[];
  const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_team_catalog_capabilities"?capabilities:receipt}});
  assert.deepEqual(await b.editTeamCatalog(host,view,edit),receipt);
  assert.deepEqual(calls,[["get_team_catalog_capabilities",{}],["edit_team_catalog",{scope,edit:{...edit,expectedAssignmentRevision:4}}]]);
  for(const bad of [{...receipt,snapshot:{...changed,revision:4}},{...receipt,snapshot:{...changed,workspaceEpoch:"8"}},{...receipt,snapshot:{...view,revision:5}},{...receipt,disposition:"no-change"}])assert.throws(()=>validateTeamReceipt(bad,scope,view,teamEditPayload(edit,view)));
  let writes=0;const unknown=createBridge({invoke:async(c)=>{if(c==="get_team_catalog_capabilities")return capabilities;writes++;throw Error("unknown")}});await assert.rejects(unknown.editTeamCatalog(host,view,edit));assert.equal(writes,1);
});


// Actual maximum admitted catalog: 128 members, 1024 tasks, every later
// task depends on the nearest 64 predecessors. All names/IDs/order/status
// are real validated synthetic rows; no network or execution capability.
function maximumCatalog(){
  const members=Array.from({length:128},(_,i)=>({
    id:String(i+3),kind:"agent-seat",name:"Member "+i,roleLabel:"Planned",configRevision:i+3
  }));
  const tasks=Array.from({length:1024},(_,i)=>{
    const id=i+131;
    const dependencies=Array.from({length:Math.min(i,64)},(_,n)=>String(id-Math.min(i,64)+n));
    return {id:String(id),kind:"planned-execution",title:"Task "+i,description:"",
      assignee:members[i%members.length].id,assignmentRevision:id,
      dependencies,dependencyRevision:id,modifiedRevision:id,manualCompletedRevision:null,
      status:dependencies.length?"dependency-blocked":"execution-prerequisites-met",blockedBy:[...dependencies]};
  });
  const revision=1154;
  return {workspaceId:"1",workspaceEpoch:"7",revision,members,tasks};
}
function countIdReads(catalog){
  let reads=0;
  function tracked(rows){
    return rows.map(row=>{
      const id=row.id;
      return {...row,get id(){reads++;return id}};
    });
  }
  return {catalog:{...catalog,members:tracked(catalog.members),tasks:tracked(catalog.tasks)},
    reads:()=>reads};
}
test("maximum valid team DAG indexes each row once, preserving exact labels and order",()=>{
  const raw=maximumCatalog(),bigScope={workspaceId:raw.workspaceId,workspaceEpoch:raw.workspaceEpoch,expectedRevision:raw.revision};
  const known=validateTeamCatalog(raw,bigScope);
  assert.deepEqual(known,raw);
  const tracked=countIdReads(known),index=teamCatalogIndex(tracked.catalog);
  assert.equal(index.members.size,128);
  assert.equal(index.tasks.size,1024);
  assert.equal(tracked.reads(),1152);
  assert.deepEqual([...index.members.keys()],known.members.map(m=>m.id));
  assert.deepEqual([...index.tasks.keys()],known.tasks.map(t=>t.id));
  let edgeLabels=0;
  for(const row of known.tasks){
    assert.equal(index.members.get(row.assignee).name,"Member "+((Number(row.id)-131)%128));
    for(const ids of [row.dependencies,row.blockedBy]){
      for(const id of ids){
        assert.equal(index.tasks.get(id).title,"Task "+(Number(id)-131));
        edgeLabels++;
      }
    }
  }
  // Exact graph edge count: first 64 tasks have 0..63 predecessors,
  // remaining 960 have 64. Each edge appears as dependency and blocker.
  assert.equal(edgeLabels,2*(64*63/2+960*64));
  assert.equal(tracked.reads(),1152); // label lookups didn't rescan row IDs
});
test("maximum DAG edit traverses indexed dependencies, retaining graph refusal",()=>{
  const raw=maximumCatalog(),bigScope={workspaceId:raw.workspaceId,workspaceEpoch:raw.workspaceEpoch,expectedRevision:raw.revision};
  const known=validateTeamCatalog(raw,bigScope);
  const tracked=countIdReads(known),last=known.tasks.at(-1);
  const dependencies=[...last.dependencies].reverse();
  assert.deepEqual(teamEditPayload({type:"set-dependencies",taskId:last.id,dependencies},tracked.catalog),
    {type:"set-dependencies",taskId:last.id,expectedDependencyRevision:last.dependencyRevision,dependencies:last.dependencies});
  // One pass per member/task plus the selected task ID for self/receipt.
  assert.ok(tracked.reads()<=1154,"indexed edit must not scan row IDs per graph edge");
  const first=known.tasks[0];
  for(const deps of [[last.id],["999999"],[first.id],[last.id,last.id]]){
    assert.throws(()=>teamEditPayload({type:"set-dependencies",taskId:first.id,dependencies:deps},known));
  }
  assert.throws(()=>validateTeamCatalog({...raw,tasks:[...raw.tasks.slice(0,-1),{...raw.tasks.at(-1),id:first.id}]},bigScope));
  const cyclic={...raw,tasks:[{...raw.tasks[0],dependencies:[last.id],blockedBy:[last.id],status:"dependency-blocked"},...raw.tasks.slice(1)]};
  assert.throws(()=>validateTeamCatalog(cyclic,bigScope));
  const unknown={...raw,tasks:[{...raw.tasks[0],dependencies:["999999"],blockedBy:["999999"],status:"dependency-blocked"},...raw.tasks.slice(1)]};
  assert.throws(()=>validateTeamCatalog(unknown,bigScope));
});
test("lookup preserves first-match order on direct duplicate input, without admitting it",()=>{
  const duplicate={...view,members:[member,{...member,name:"Other",kind:"human"}],
    tasks:[task,{...task,title:"Other"}]};
  const index=teamCatalogIndex(duplicate);
  assert.equal(index.members.get(member.id),member);
  assert.equal(index.tasks.get(task.id),task);
  assert.deepEqual(teamEditPayload({type:"assign",taskId:task.id,memberId:member.id},duplicate),
    {type:"assign",taskId:task.id,expectedAssignmentRevision:4,memberId:member.id});
  assert.throws(()=>validateTeamCatalog(duplicate,scope));
});
