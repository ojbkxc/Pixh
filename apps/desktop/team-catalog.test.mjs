import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,teamCatalogScope,validateTeamCatalog,teamEditPayload,validateTeamReceipt} from "./bridge.mjs";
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
