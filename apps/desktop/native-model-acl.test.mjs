import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { runInNewContext } from "node:vm";

const native = new URL("./src-tauri/", import.meta.url);
const read = path => readFileSync(new URL(path, native), "utf8");
const json = path => JSON.parse(read(path));
const commands = block => [...block.matchAll(/"([a-z][a-z0-9_]*)"/g)].map(match => match[1]);
const permission = command => `allow-${command.replaceAll("_", "-")}`;
const PRODUCT_ONLY = ["get_purge_settings", "set_purge_settings", "forget_provider_credential", "set_provider_profile_state"];

test("model-only and optional team product handlers, manifests, and capabilities agree", () => {
  const build = read("build.rs"), main = read("src/main.rs");
  const manifest = build.match(/macro_rules! model_manifest_commands[\s\S]*?=> \{\s*&\[([\s\S]*?)\]\s*\};\s*\}/);
  const normalArm = build.match(/let commands: &'static \[&'static str\] = if model_runtime \{([\s\S]*?)\} else if team_webview_smoke/);
  const teamArm = normalArm?.[1].match(/if team_product \{\s*model_manifest_commands!\(([\s\S]*?)\)\s*\} else \{\s*model_manifest_commands!\(\)\s*\}/);
  assert.ok(manifest && normalArm && teamArm, "model/optional team manifest missing");
  const modelCommands = commands(manifest[1]), extraTeamCommands=commands(teamArm[1]);
  const handler=main.match(/macro_rules! model_native_handlers[\s\S]*?=> \{\s*tauri::generate_handler!\[([\s\S]*?)\]\s*\};\s*\}/);
  const teamHandlers=main.match(/#\[cfg\(feature = "native-team-product"\)\]\s+let builder = builder\.invoke_handler\(model_native_handlers!\(([\s\S]*?)\)\);/);
  assert.ok(handler && teamHandlers,"shared model and optional team handler registry missing");
  assert.match(main,/#\[cfg\(all\(feature = "native-model-runtime", not\(feature = "native-team-product"\)\)\)\]\s+let builder = builder\.invoke_handler\(model_native_handlers!\(\)\);/);
  const names=block=>block.replace(/\$\(\$extra\),\*/g,"").split(",").map(name=>name.trim()).filter(Boolean).map(name=>name.replace(/^model_host::(?:team_host::)?/,""));
  const nativeCommands=names(handler[1]), nativeTeam=names(teamHandlers[1]);
  const teamExpected=["get_team_catalog_setup","enable_team_catalog","get_team_catalog_capabilities","read_team_catalog","edit_team_catalog"];
  assert.equal(new Set(modelCommands).size, modelCommands.length);
  assert.deepEqual([...modelCommands].sort(), [...nativeCommands].sort());
  assert.deepEqual([...extraTeamCommands].sort(), [...teamExpected].sort());
  assert.deepEqual([...extraTeamCommands].sort(), [...nativeTeam].sort());
  assert.ok(extraTeamCommands.every(x=>!modelCommands.includes(x)));
  const base = json("tauri.conf.json").app.security.capabilities;
  const overlay = json("tauri.model-runtime-overlay.json").app.security.capabilities;
  const teamOverlay=json("tauri.team-product-overlay.json").app.security.capabilities;
  assert.deepEqual(overlay, [...base, "pixh-model"]);
  assert.deepEqual(teamOverlay,[...overlay,"pixh-team-product"]);
  const baseAssets=json("tauri.conf.json").build.frontendDist;
  const teamAssets=json("tauri.team-product-overlay.json").build.frontendDist;
  assert.deepEqual(teamAssets,baseAssets,"team overlay must preserve exact branded frontend assets");
  assert.equal(teamAssets.filter(x=>x==="../pixh.png").length,1);
  assert.equal(teamAssets.filter(x=>x==="../team-manual-lifecycle.mjs").length,1);
  assert.equal(teamAssets.filter(x=>x==="../markdown.mjs").length,1);
  assert.ok(!base.includes("pixh-model")&&!base.includes("pixh-team-product"));
  const granted=ids=>ids.flatMap(name=>{
    const scope=json(`capabilities/${name}.json`);
    assert.deepEqual(scope.windows,["main"]);
    assert.equal(scope.remote,undefined,"no remote capability");
    return scope.permissions;
  });
  assert.deepEqual([...new Set(granted(overlay))].sort(), modelCommands.map(permission).sort());
  assert.deepEqual([...new Set(granted(teamOverlay))].sort(), [...modelCommands,...extraTeamCommands].map(permission).sort());
  for(const command of PRODUCT_ONLY){
    assert.equal(modelCommands.filter(name=>name===command).length,1);
    assert.ok(json("capabilities/pixh-model.json").permissions.includes(permission(command)));
    assert.equal(commands(build.slice(normalArm.index+normalArm[0].length)).includes(command), false);
    for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-model.json")
      assert.equal(json(`capabilities/${name}`).permissions.includes(permission(command)),false,name);
  }
  for(const command of ["get_team_catalog_setup","enable_team_catalog"]){
    for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-team-product.json")
      assert.equal(json(`capabilities/${name}`).permissions.includes(permission(command)),false,name);
    assert.equal(commands(build.slice(normalArm.index+normalArm[0].length)).includes(command),false);
  }
  assert.match(build,/include_str!\("tauri.team-product-overlay.json"\)/);
  assert.match(build,/include_str!\("tauri.model-runtime-overlay.json"\)/);
});

test("actual injected product bridge admits only exact lifecycle, disconnect and purge payloads", async () => {
  const main=read("src/main.rs");
  const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
  const model=main.match(/let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const tail="command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
  assert.ok(base && model);
  assert.equal(base.split(tail).length,2);
  function instantiate(script) {
    const calls=[];
    const window={__TAURI__:{core:{invoke:(command,payload)=>{
      calls.push([command,payload]);return Promise.resolve({status:"fixture"});
    }}}};
    window.top=window;
    runInNewContext(script,{window});
    return {calls,bridge:window.pixhHost};
  }
  const normal=instantiate(base),product=instantiate(base.replace(tail,model));
  const teamReplacement=main.match(/let team_replacement = r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(teamReplacement);
  const modelScript=base.replace(tail,model);
  assert.equal(modelScript.split(" : null;").length,2);
  const team=instantiate(modelScript.replace(" : null;",teamReplacement));
  const payload={expectedCatalogRevision:3,profileId:"1",profileRevision:3};
  const lifecycle={...payload,state:"removed"};
  await assert.rejects(normal.bridge.invoke("set_provider_profile_state",lifecycle));
  await assert.rejects(product.bridge.invoke("set_provider_profile_state",{...lifecycle,approved:true}));
  await assert.rejects(product.bridge.invoke("set_provider_profile_state",{...lifecycle,credential:"fixture"}));
  await assert.rejects(product.bridge.invoke("set_provider_profile_state",payload));
  await assert.rejects(normal.bridge.invoke("forget_provider_credential",payload));
  await assert.rejects(normal.bridge.invoke("get_purge_settings",{}));
  await assert.rejects(normal.bridge.invoke("set_purge_settings",{settings:{}}));
  await assert.rejects(product.bridge.invoke("forget_provider_credential",{...payload,approved:true}));
  await assert.rejects(product.bridge.invoke("forget_provider_credential",{...payload,credential:"fixture"}));
  await assert.rejects(product.bridge.invoke("forget_provider_credential",{profileId:"1",profileRevision:3}));
  await assert.rejects(product.bridge.invoke("get_purge_settings",{settings:{}}));
  await assert.rejects(product.bridge.invoke("set_purge_settings",{settings:{},approved:true}));
  assert.equal(product.calls.length,0);
  await product.bridge.invoke("forget_provider_credential",payload);
  await product.bridge.invoke("set_provider_profile_state",lifecycle);
  await product.bridge.invoke("get_purge_settings",{});
  await product.bridge.invoke("set_purge_settings",{settings:{}});
  assert.deepEqual(product.calls,[
    ["forget_provider_credential",payload],["set_provider_profile_state",lifecycle],["get_purge_settings",{}],["set_purge_settings",{settings:{}}]
  ]);
  assert.equal(normal.calls.length,0);
  const teamPayloads=[["get_team_catalog_setup",{}],["enable_team_catalog",{expectedRevision:2}],
    ["get_team_catalog_capabilities",{}],["read_team_catalog",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2}],
    ["edit_team_catalog",{scope:{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2},edit:{type:"start-human-task",taskId:"4",expectedTaskRevision:2}}]];
  for(const [name,payload] of teamPayloads){
    await assert.rejects(normal.bridge.invoke(name,payload));
    await assert.rejects(product.bridge.invoke(name,payload));
    await assert.rejects(team.bridge.invoke(name,{...payload,approved:true}));
    await team.bridge.invoke(name,payload);
  }
  assert.deepEqual(team.calls,teamPayloads);
  assert.equal(normal.calls.length,0);
  assert.equal(product.calls.length,4);
});
