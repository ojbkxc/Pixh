import test from "node:test";
import assert from "node:assert/strict";
import {createBridge,validateSnapshot,validatePluginInventory,pluginChangeSpec,pluginApplyReadback,pluginErrorKind} from "./bridge.mjs";
const h=c=>c.repeat(64),id="pixh.plugin.redact",sessionId="1".repeat(32),requestId="2".repeat(32);
const s={schema:1,revision:0,workspaces:[],selectedWorkspaceId:null,runs:[],capabilities:{runtime:false,teams:false,pluginManagement:true}};
const source={sourceId:"local_pixh",signerId:"pixh_signer",signerKeySha256:h("a"),pluginIds:[id]};
const pack=(version,hash,state=null)=>({plugin_id:id,kind:"core_wasm",abi:"core1_v1",version,source_id:source.sourceId,signer_id:source.signerId,signer_key_sha256:source.signerKeySha256,state,
  pack_sha256:h(hash),manifest_sha256:h("b"),payload_sha256:h("c"),pack_bytes:1000,required_capabilities:["redact_context"],optional_capabilities:[]});
const stamp=(revision,hash)=>({revision:String(revision),stateSha256:h(hash)});
const v1=pack("1.0.0","1"),v2=pack("2.0.0","2"),installed1={...v1,state:"installed_inactive"},installed2={...v2,state:"installed_inactive"};
const empty={managementOnly:true,sessionId,status:"ready",stamp:stamp(0,"0"),installed:[],offers:[],rollbackCandidates:[],trustedSources:[source]};
const imported={...empty,offers:[v1]},installed={...imported,stamp:stamp(1,"1"),installed:[installed1]};
test("plugin inventory is explicit native management, trusted exact public metadata, recovery is never partially ready",async()=>{
  assert.equal(validateSnapshot(s).capabilities.pluginManagement,true);
  assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,pluginManagement:"true"}}));
  assert.deepEqual(validatePluginInventory(empty),empty);
  assert.deepEqual(validatePluginInventory({...installed,offers:[v2]}),{...installed,offers:[v2]});
  const updated={...installed,stamp:stamp(2,"2"),installed:[installed2],offers:[v2],rollbackCandidates:[installed1]};
  assert.deepEqual(validatePluginInventory(updated),updated);
  const recovery={...updated,status:"needs_recovery",stamp:null,installed:[],offers:[],rollbackCandidates:[]};
  assert.deepEqual(validatePluginInventory(recovery),recovery);
  for(const bad of [
    {...updated,sessionId:"0".repeat(32)},
    {...updated,stamp:{...updated.stamp,revision:"02"}},
    {...updated,installed:[{...installed2,rootPath:"/private"}]},
    {...updated,installed:[{...installed2,state:"running"}]},
    {...updated,installed:[{...installed2,signer_key_sha256:h("f")}]},
    {...updated,installed:[{...installed2,version:"02.0.0"}]},
    {...updated,installed:[{...installed2,pack_bytes:100000000}]},
    {...updated,offers:[{...v2,required_capabilities:["redact_context","redact_context"]}]},
    {...updated,rollbackCandidates:[installed2]},
    {...updated,trustedSources:[{...source,publicKeyHex:h("a")}]},
    {...recovery,rollbackCandidates:[installed1]},
    {...updated,installed:[installed2,installed2]}
  ])assert.throws(()=>validatePluginInventory(bad));
  assert.equal(pluginErrorKind("__proto__"),"unknown");
  const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return empty}});
  const absent={...s,capabilities:{runtime:false,teams:false}};
  await assert.rejects(b.pluginInventory(absent));await assert.rejects(b.openPluginManagement(absent));
  await assert.rejects(b.importPluginOffer(s,empty,"untrusted"));
  assert.equal(calls.length,0);
});
test("plugin lifecycle uses only exact reviewed stamp, hashes and request ID; requires matching actual inventory",async()=>{
  let reply=imported;const calls=[],b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return reply}});
  assert.deepEqual(await b.importPluginOffer(s,empty,source.sourceId),imported);
  assert.deepEqual(calls.at(-1),["import_plugin_offer",{sessionId,sourceId:source.sourceId}]);
  const spec=pluginChangeSpec(imported,"install",id);
  const receipt={managementOnly:true,outcome:"applied",requestId,action:"install",pluginId:id,beforeStamp:empty.stamp,afterStamp:installed.stamp,verifiedAfter:installed1};
  reply=receipt;assert.deepEqual(await b.reviewPluginChange(s,imported,"install",id,requestId),receipt);
  assert.deepEqual(calls.at(-1),["review_plugin_change",{sessionId,requestId,revision:"0",stateSha256:empty.stamp.stateSha256,action:"install",pluginId:id,expectedPreviousPackSha256:null,proposedNextPackSha256:v1.pack_sha256}]);
  assert.equal(pluginApplyReadback(imported,installed,spec,receipt),true);
  assert.equal(pluginApplyReadback(imported,{...installed,installed:[]},spec,receipt),false);
  assert.equal(pluginApplyReadback(imported,{...installed,sessionId:"3".repeat(32)},spec,receipt),false);
  for(const bad of [{...receipt,requestId:"3".repeat(32)},{...receipt,afterStamp:stamp(2,"2")},{...receipt,verifiedAfter:{...installed1,state:"disabled"}},{...receipt,extra:true}]){
    reply=bad;await assert.rejects(b.reviewPluginChange(s,imported,"install",id,requestId));
  }
  reply={...receipt,outcome:"unknown",afterStamp:null,verifiedAfter:null};
  assert.equal((await b.reviewPluginChange(s,imported,"install",id,requestId)).outcome,"unknown");
  assert.equal(pluginApplyReadback(imported,installed,spec,reply),false);
  const updateBefore={...installed,offers:[v2]},updated={...updateBefore,stamp:stamp(2,"2"),installed:[installed2],rollbackCandidates:[installed1]};
  const update=pluginChangeSpec(updateBefore,"update",id);
  assert.equal(update.expectedPreviousPackSha256,v1.pack_sha256);assert.equal(update.proposedNextPackSha256,v2.pack_sha256);
  assert.equal(pluginApplyReadback(updateBefore,updated,update,{...receipt,afterStamp:updated.stamp}),true);
  const rollback=pluginChangeSpec(updated,"rollback",id);
  assert.equal(rollback.proposedNextPackSha256,v1.pack_sha256);
  assert.throws(()=>pluginChangeSpec({...updated,rollbackCandidates:[]},"rollback",id));
  assert.throws(()=>pluginChangeSpec({...installed,offers:[v1]},"update",id));
  await assert.rejects(b.reviewPluginChange(s,installed,"activate",id,requestId));
  reply={managementOnly:true,sessionClosed:true};
  assert.deepEqual(await b.closePluginManagement(s,updated),reply);
  assert.deepEqual(calls.at(-1),["close_plugin_management",{sessionId}]);
});
