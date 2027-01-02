import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validateProjectGrant,projectComponents,projectScope,projectAccessMode} from "./bridge.mjs";
const s={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Project"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:true,projectReadOnly:true}};
const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:5};
const grant={grantId:"22",workspaceId:"1",workspaceEpoch:"7",revision:5,displayName:"fixture-project"};
const wire={grantId:"22",workspaceId:"1",workspaceEpoch:"7",revision:5};
test("project scope/capability is explicit, exact descriptor not native root path",async()=>{
  let response=null;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  assert.equal(validateSnapshot(s).capabilities.projectReadOnly,true);
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,projectReadOnly:"true"}}));
  await assert.rejects(b.projectGrant({...s,capabilities:{...s.capabilities,projectReadOnly:false}}));
  await assert.rejects(b.chooseProjectRoot({...s,selectedWorkspaceId:null}));assert.equal(calls.length,0);
  assert.equal(await b.projectGrant(s),null);assert.deepEqual(calls.at(-1),["get_project_grant",scope]);
  response={status:"denied"};assert.deepEqual(await b.chooseProjectRoot(s),response);
  assert.deepEqual(calls.at(-1),["choose_project_root",scope]);
  response={status:"granted",...grant};assert.deepEqual(await b.chooseProjectRoot(s),response);
  for(const bad of [{...grant,rootPath:"/private/root"},{...grant,revision:4},{...grant,workspaceEpoch:"8"},{...grant,grantId:"01"},{...grant,displayName:"../root"}])
    assert.throws(()=>validateProjectGrant(bad,s));
  response={status:"revoked",...wire};assert.deepEqual(await b.revokeProjectGrant(s,grant),response);
  assert.deepEqual(calls.at(-1),["revoke_project_grant",{...scope,grantId:"22"}]);
});
test("project components follow bounded native relative grammar, no arbitrary paths or reserved secrets",async()=>{
  assert.deepEqual(projectComponents(["中文","README.md"]),["中文","README.md"]);
  assert.deepEqual(projectComponents([]),[]);
  for(const name of ["","..",".env","/tmp","a/b","a\\b","foo:bar","a?b","trailing ","bad.","\u200fhidden","con.txt","LPT¹","secret.json","id_rsa","private-key.txt","file.pem","a".repeat(256)])
    assert.throws(()=>projectComponents([name]),name);
  assert.throws(()=>projectComponents(Array(17).fill("x")));
  assert.throws(()=>projectComponents(Array(9).fill("x".repeat(255))));
  assert.throws(()=>projectComponents([],false));
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return {}}});
  await assert.rejects(b.listProjectDirectory(s,grant,[".."]));
  await assert.rejects(b.readProjectText(s,grant,[]));
  await assert.rejects(b.readProjectText({...s,revision:6},grant,["README.md"]));
  assert.equal(calls.length,0);
});
test("project listing and text require exact scope, bounded bodies, no hidden names or unexpected data",async()=>{
  let response={...wire,entries:[{kind:"directory",name:"src",bytes:null},{kind:"file",name:"README.md",bytes:9}],excluded:2};
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  assert.deepEqual(await b.listProjectDirectory(s,grant,[]),response);
  assert.deepEqual(calls.at(-1),["list_project_directory",{...scope,grantId:"22",components:[]}]);
  for(const bad of [{...response,grantId:"23"},{...response,revision:6},{...response,entries:[...response.entries,response.entries[0]]},
    {...response,entries:[{kind:"file",name:".env",bytes:1}]},{...response,entries:[{kind:"file",name:"x",bytes:-1}]},{...response,excluded:4097}]){
    response=bad;await assert.rejects(b.listProjectDirectory(s,grant,[]));
  }
  const text="你好\n<b>x</b>";
  response={...wire,text,bytes:new TextEncoder().encode(text).length};assert.deepEqual(await b.readProjectText(s,grant,["src","README.md"]),response);
  assert.deepEqual(calls.at(-1),["read_project_text",{...scope,grantId:"22",components:["src","README.md"]}]);
  for(const bad of [{...response,bytes:1},{...response,text:"\0",bytes:1},{...response,text:"\ud800",bytes:3},{...response,grantId:"23"},{...response,text:"x".repeat(1048577),bytes:1048577},{...response,rootPath:"/hidden"}]){
    response=bad;await assert.rejects(b.readProjectText(s,grant,["src","README.md"]));
  }
});

test("explicit mutually exclusive metadata capability uses only chooser, grant, list and revoke; never text",async()=>{
  const metadata={...s,capabilities:{runtime:false,teams:true,projectMetadata:true}};
  const calls=[];let value=null;const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return value}});
  assert.equal(validateSnapshot(metadata).capabilities.projectMetadata,true);
  assert.deepEqual(projectScope(metadata),scope);
  for(const bad of [
    {...metadata,capabilities:{...metadata.capabilities,projectMetadata:"true"}},
    {...metadata,capabilities:{...metadata.capabilities,projectReadOnly:true}},
  ]){assert.throws(()=>validateSnapshot(bad));await assert.rejects(b.projectGrant(bad))}
  assert.equal(projectScope({...metadata,capabilities:{...metadata.capabilities,projectReadOnly:true}}),null);
  assert.equal(await b.projectGrant(metadata),null);
  value={status:"granted",...grant};assert.deepEqual(await b.chooseProjectRoot(metadata),value);
  value={...wire,entries:[{name:"src",kind:"directory",bytes:null},{name:"README.md",kind:"file",bytes:12}],excluded:0};
  assert.deepEqual(await b.listProjectDirectory(metadata,grant,[]),value);
  await assert.rejects(b.readProjectText(metadata,grant,["README.md"]));
  await assert.rejects(b.listProjectDirectory({...metadata,capabilities:{...metadata.capabilities,projectMetadata:false}},grant,[]));
  value={status:"revoked",...wire};assert.deepEqual(await b.revokeProjectGrant(metadata,grant),value);
  assert.deepEqual(calls.map(([c])=>c),["get_project_grant","choose_project_root","list_project_directory","revoke_project_grant"]);
});

test("owned-area is an explicit narrower full-read companion; no path, provisioning or additional IPC",async()=>{
  const owned={...s,capabilities:{...s.capabilities,projectOwnedArea:true}};
  assert.equal(validateSnapshot(owned).capabilities.projectOwnedArea,true);
  assert.equal(projectAccessMode(owned),"owned-area");
  assert.equal(projectAccessMode(s),"text");
  assert.equal(projectAccessMode({...s,capabilities:{...s.capabilities,projectReadOnly:false,projectMetadata:true}}),"metadata");
  assert.deepEqual(projectScope(owned),scope);
  const calls=[];let value=null;const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return value}});
  for(const cap of [{...s.capabilities,projectOwnedArea:"yes"},{...s.capabilities,projectReadOnly:false,projectOwnedArea:true},
    {...s.capabilities,projectReadOnly:false,projectMetadata:true,projectOwnedArea:true},{...s.capabilities,projectReadOnly:true,projectMetadata:true,projectOwnedArea:true}]){
    const invalid={...s,capabilities:cap};
    assert.throws(()=>validateSnapshot(invalid));assert.equal(projectAccessMode(invalid),null);
    await assert.rejects(b.projectGrant(invalid));await assert.rejects(b.chooseProjectRoot(invalid));await assert.rejects(b.readProjectText(invalid,grant,["README.md"]));
  }
  assert.equal(calls.length,0);
  await b.projectGrant(owned);
  value={status:"granted",...grant};await b.chooseProjectRoot(owned);
  value={...wire,entries:[{kind:"file",name:"README.md",bytes:4}],excluded:0};await b.listProjectDirectory(owned,grant,[]);
  value={...wire,text:"read",bytes:4};await b.readProjectText(owned,grant,["README.md"]);
  value={status:"revoked",...wire};await b.revokeProjectGrant(owned,grant);
  assert.deepEqual(calls,[["get_project_grant",scope],["choose_project_root",scope],["list_project_directory",{...scope,grantId:"22",components:[]}],
    ["read_project_text",{...scope,grantId:"22",components:["README.md"]}],["revoke_project_grant",{...scope,grantId:"22"}]]);
});
