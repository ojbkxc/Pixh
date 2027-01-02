import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { runInNewContext } from "node:vm";

const native=new URL("./src-tauri/",import.meta.url);
const read=path=>readFileSync(new URL(path,native),"utf8");
const json=path=>JSON.parse(read(path));
const expected=["get_plugin_inventory","open_plugin_management","import_plugin_offer","review_plugin_change","close_plugin_management"];
const permission=name=>"allow-"+name.replaceAll("_","-");

test("plugin management candidate exact handler-manifest-overlay only, no runtime execution",()=>{
  const build=read("build.rs"),main=read("src/main.rs");
  const arm=build.match(/if plugin_management \{\s*model_manifest_commands!\(([\s\S]*?)\)\s*\} else if project_worker/);
  const handler=main.match(/#\[cfg\(all\(\s*feature = "native-plugin-management",\s*target_os = "linux",\s*not\(feature = "native-workspace-combined"\)\s*\)\)\]\s*let builder = builder\.invoke_handler\(model_native_handlers!\(([\s\S]*?)\)\);/);
  assert.ok(arm&&handler);
  assert.deepEqual([...arm[1].matchAll(/"([a-z_]+)"/g)].map(x=>x[1]),expected);
  assert.deepEqual([...handler[1].matchAll(/native_plugins::([a-z_]+)/g)].map(x=>x[1]),expected);
  const base=json("tauri.conf.json").app.security.capabilities,model=json("tauri.model-runtime-overlay.json").app.security.capabilities;
  assert.deepEqual(json("tauri.plugin-management-overlay.json").app.security.capabilities,[...model,"pixh-plugin-management"]);
  assert.ok(!base.includes("pixh-plugin-management")&&!model.includes("pixh-plugin-management"));
  const cap=json("capabilities/pixh-plugin-management.json");
  assert.deepEqual(cap.windows,["main"]);
  assert.equal(cap.remote,undefined);
  assert.deepEqual(cap.permissions,expected.map(permission));
  for(const file of readdirSync(new URL("capabilities/",native)))if(file.endsWith(".json")&&file!=="pixh-plugin-management.json")
    assert.ok(expected.every(cmd=>!json("capabilities/"+file).permissions.includes(permission(cmd))),file);
  assert.match(build,/!plugin_management\s*\|\|\s*workspace_combined\s*\|\|\s*\(model_runtime\s*&& !team_product\s*&& !team_execution_product\s*&& !project_product\s*&& !quit_rehearsal\s*&& !project_rehearsal\s*&& !mac_metadata\s*&& !model_discovery\s*&& !team_wave_product\s*&& std::env::var\("CARGO_CFG_TARGET_OS"\)\.ok\(\)\.as_deref\(\) == Some\("linux"\)/);
  assert.match(build,/if plugin_management \{\s*include_str!\("tauri.plugin-management-overlay.json"\)/);
  assert.match(build,/!overlay.contains\("pixh-plugin-management"\)/);
  assert.match(main,/not\(feature = "native-plugin-management"\)/);
  assert.match(read("src/host.rs"),/plugins\.ready\(\)/);
  assert.match(read("src/native_plugins.rs"),/manager unavailable|native plugin management unavailable/);
});

test("actual injected plugin bridge only accepts bounded action and local chooser payloads",async()=>{
  const main=read("src/main.rs");
  const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
  const model=main.match(/fn model_bridge\(\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const plugin=main.match(/fn plugin_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(base&&model&&plugin);
  const tail="command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
  function instantiate(script){
    const calls=[];
    const window={__TAURI__:{core:{invoke:(command,payload)=>{calls.push([command,payload]);return Promise.resolve({fixture:true});}}}};
    window.top=window;
    runInNewContext(script,{window});
    return {calls,api:window.pixhHost};
  }
  const normal=instantiate(base),modelScript=base.replace(tail,model),ordinary=instantiate(modelScript),candidate=instantiate(modelScript.replace(" : null;",plugin));
  const sessionId="0".repeat(31)+"1",requestId="0".repeat(31)+"2";
  const change={sessionId,requestId,revision:"0",stateSha256:"a".repeat(64),action:"install",pluginId:"pixh.plugin.synthetic",expectedPreviousPackSha256:null,proposedNextPackSha256:"b".repeat(64)};
  const payloads=[["get_plugin_inventory",{}],["open_plugin_management",{}],["import_plugin_offer",{sessionId,sourceId:"fixture"}],["review_plugin_change",change],["close_plugin_management",{sessionId}]];
  for(const [name,payload] of payloads){
    for(const other of [normal,ordinary])await assert.rejects(other.api.invoke(name,payload));
    for(const extra of [{approved:true},{path:"/not-a-real-file"},{publicKeyHex:"0".repeat(64)},{packageBytes:[1]},{trust:{}}])
      await assert.rejects(candidate.api.invoke(name,{...payload,...extra}));
    for(const key of Object.keys(payload)){const incomplete={...payload};delete incomplete[key];await assert.rejects(candidate.api.invoke(name,incomplete));}
    await candidate.api.invoke(name,payload);
  }
  for(const name of ["execute_plugin","enable_plugin","activate_plugin","download_plugin","set_plugin_trust"])
    await assert.rejects(candidate.api.invoke(name,{sessionId}));
  assert.deepEqual(candidate.calls,payloads);
  assert.equal(normal.calls.length,0);
  assert.equal(ordinary.calls.length,0);
});
