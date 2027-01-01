import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,providerInputIssue,validateSnapshot,validateProviderProfiles,activeModelProfile} from "./bridge.mjs";
const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:true,teams:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true}};
const known={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:0,profiles:[],activeProfileId:null,activeProfileRevision:null};
const local="local-loopback-anonymous",https="public-https",url="http://127.0.0.1:11434/v1/chat/completions";
const row={id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous",transport:local};
const ready={...known,catalogRevision:3,profiles:[row],activeProfileId:"10",activeProfileRevision:3};
test("literal local transport explicitly permits only exact loopback URL with nondefault port and no credential",()=>{
  for(const endpoint of [url,"http://[::1]:65535/v1/chat/completions","http://127.0.0.1:1/v1"])
    assert.equal(providerInputIssue(endpoint,"fixture-model","anonymous",null,local),null);
  for(const endpoint of ["http://127.0.0.1/v1","http://127.0.0.1:80/v1","http://127.0.0.1:0/v1","http://127.0.0.1:65536/v1","http://127.1:11434/v1","http://127.0.0.2:11434/v1","http://localhost:11434/v1","http://192.168.1.2:11434/v1","http://[0:0:0:0:0:0:0:1]:11434/v1","http://[::ffff:127.0.0.1]:11434/v1","http://127.0.0.1:11434/","http://127.0.0.1:11434/v1?x=1","http://127.0.0.1:11434/v1#x","http://a@127.0.0.1:11434/v1","http://127.0.0.1:11434/a/../v1","https://127.0.0.1:11434/v1"])
    assert.equal(providerInputIssue(endpoint,"fixture-model","anonymous",null,local),"endpoint",endpoint);
  assert.equal(providerInputIssue(url,"fixture-model","bearer-required","synthetic",local),"mode");
  assert.equal(providerInputIssue(url,"fixture-model","anonymous","synthetic",local),"credential");
  assert.equal(providerInputIssue(url,"fixture-model","anonymous",null),"endpoint");
  assert.equal(providerInputIssue(url,"fixture-model","anonymous",null,null),"transport");
  assert.equal(providerInputIssue("https://fixture.invalid/v1","fixture-model","bearer-required","synthetic",https),null);
});
test("native optional transport capability and per-row metadata are exact and unavailable cannot be active",async()=>{
  assert.equal(validateSnapshot(s).capabilities.modelLocalTransport,true);
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,modelDisconnect:false}}));
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,modelLocalTransport:"true"}}));
  assert.deepEqual(activeModelProfile(validateProviderProfiles(ready,true,true)),row);
  const {transport,...legacy}=row;let response={...ready,profiles:[legacy]};
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  await assert.rejects(b.providerProfiles(s));assert.deepEqual(await b.providerProfiles({...s,capabilities:{...s.capabilities,modelLocalTransport:false}}),response);
  response=ready;assert.deepEqual(await b.providerProfiles(s),ready);
  await assert.rejects(b.providerProfiles({...s,capabilities:{...s.capabilities,modelLocalTransport:false}}));
  for(const bad of [{...row,transport:"unavailable"},{...row,mode:"bearer-required",credentialStatus:"ready"},{...row,transport:null},{...row,endpoint:url}])
    assert.throws(()=>validateProviderProfiles({...ready,profiles:[bad]},true,true));
  const removed={...ready,profiles:[{...row,state:"removed",credentialStatus:"missing",transport:"unavailable"}],activeProfileId:null,activeProfileRevision:null};
  assert.deepEqual(validateProviderProfiles(removed,true,true),removed);
});
test("explicit local create/reactivate carries transport, no key, exactly once; legacy HTTPS shape unchanged",async()=>{
  let response={status:"activated",catalogRevision:3,profileId:"10",profileRevision:3};const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return response}});
  for(const args of [[known,url,"fixture-model","anonymous",null],[known,url,"fixture-model","anonymous",null,local],[known,url,"fixture-model","anonymous",null,null,s],[known,url,"fixture-model","bearer-required","synthetic",local,s],[known,url,"fixture-model","anonymous","synthetic",local,s]])
    await assert.rejects(b.createProviderProfile(...args));
  assert.equal(calls.length,0);
  assert.deepEqual(await b.createProviderProfile(known,url,"fixture-model","anonymous",null,local,s),response);
  assert.deepEqual(calls.at(-1),["create_provider_profile",{expectedCatalogRevision:0,endpoint:url,model:"fixture-model",mode:"anonymous",credential:null,transport:local}]);
  response={status:"activated",catalogRevision:4,profileId:"10",profileRevision:4};
  assert.deepEqual(await b.activateProviderProfile(ready,"10",3,null,s),response);
  assert.deepEqual(calls.at(-1),["activate_provider_profile",{expectedCatalogRevision:3,profileId:"10",profileRevision:3,credential:null,transport:local}]);
  await assert.rejects(b.activateProviderProfile(ready,"10",3,null));
  await assert.rejects(b.activateProviderProfile(ready,"10",3,"synthetic",s));
  assert.equal(calls.length,2);
  const unavailable={...ready,profiles:[{...row,transport:"unavailable",credentialStatus:"missing"}],activeProfileId:null,activeProfileRevision:null};
  await assert.rejects(b.activateProviderProfile(unavailable,"10",3,null,s));
  assert.equal(calls.length,2);
  response={status:"activated",catalogRevision:3,profileId:"10",profileRevision:3};
  await b.createProviderProfile(known,"https://fixture.invalid/v1","fixture-model","anonymous",null);
  assert.equal(Object.hasOwn(calls.at(-1)[1],"transport"),false);
});
