import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { runInNewContext } from "node:vm";

const native = new URL("./src-tauri/", import.meta.url);
const read = path => readFileSync(new URL(path, native), "utf8");
const json = path => JSON.parse(read(path));
const commands = block => [...block.matchAll(/"([a-z][a-z0-9_]*)"/g)].map(match => match[1]);
const permission = command => `allow-${command.replaceAll("_", "-")}`;
const PRODUCT_ONLY = ["pi_session_request", "list_provider_models", "get_purge_settings", "set_purge_settings", "preview_purge_settings", "forget_provider_credential", "set_provider_profile_state", "read_transcript_window"];

test("team wave is exact isolated native handler, manifest and main-window ACL",()=>{
  const build=read("build.rs"),main=read("src/main.rs");
  const names=["send_team_wave","read_team_wave"];
  const manifest=build.match(/else if team_wave_product \{\s*execution_manifest_commands!\(([\s\S]*?)\)\s*\}/);
  const handler=main.match(/#\[cfg\(all\(\s*feature = "native-team-wave-product",\s*not\(feature = "native-workspace-combined"\)\s*\)\)\]\s*let builder = builder\.invoke_handler\(execution_native_handlers!\(([\s\S]*?)\)\);/);
  assert.ok(manifest&&handler);
  assert.deepEqual(commands(manifest[1]),names);
  assert.deepEqual(handler[1].split(",").map(x=>x.trim()).filter(Boolean).map(x=>x.replace("model_host::team_execution_host::team_wave_host::","")),names);
  const base=json("tauri.team-execution-product-overlay.json"),wave=json("tauri.team-wave-product-overlay.json");
  assert.deepEqual(wave.build,base.build);
  assert.deepEqual(wave.app.security.capabilities,[...base.app.security.capabilities,"pixh-team-wave-product"]);
  const acl=json("capabilities/pixh-team-wave-product.json");
  assert.deepEqual(acl.windows,["main"]);
  assert.deepEqual(acl.permissions,names.map(permission));
  for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-team-wave-product.json"){
    for(const command of names)assert.equal(json("capabilities/"+name).permissions.includes(permission(command)),false,name);
  }
  assert.match(build,/native team wave requires its exclusive team execution overlay/);
});

test("normal, model, team, execution and explicit Linux/Windows project product handlers, manifests, and capabilities agree", () => {
  const build = read("build.rs"), main = read("src/main.rs");
  const manifest = build.match(/macro_rules! model_manifest_commands[\s\S]*?=> \{\s*&\[([\s\S]*?)\]\s*\};\s*\}/);
  const normalArm = build.match(/let commands: &'static \[&'static str\] = if model_runtime \{([\s\S]*?)\} else if team_webview_smoke/);
  const teamArm = build.match(/macro_rules! team_manifest_commands[\s\S]*?=> \{\s*model_manifest_commands!\(([\s\S]*?)\)\s*\};\s*\}/);
  const executionArm=build.match(/macro_rules! execution_manifest_commands[\s\S]*?=> \{\s*team_manifest_commands!\(([\s\S]*?)\)\s*\};\s*\}/);
  const projectArm=normalArm?.[1].match(/if project_product \{\s*execution_manifest_commands!\(([\s\S]*?)\)\s*\} else if mac_metadata \{\s*execution_manifest_commands!\([\s\S]*?\)\s*\} else if team_wave_product \{\s*execution_manifest_commands!\([\s\S]*?\)\s*\} else if team_execution_product \{\s*execution_manifest_commands!\(\)\s*\} else if team_product \{\s*team_manifest_commands!\(\)\s*\} else if anthropic_runtime \{\s*model_manifest_commands!\([\s\S]*?\)\s*\} else if model_discovery \{\s*model_manifest_commands!\("discover_provider_models"\)\s*\} else if lsp_reviewed \{\s*model_manifest_commands!\([\s\S]*?\)\s*\} else \{\s*model_manifest_commands!\(\)\s*\}/);
  const normalManifest=build.match(/\} else \{\s*&\[([^\]]+)\]\s*\}\s*;/);
  assert.ok(manifest && normalArm && teamArm && executionArm && projectArm && normalManifest,"exact model/team/execution/project manifest missing");
  const normalCommands=commands(normalManifest[1]),modelCommands=commands(manifest[1]),extraTeamCommands=commands(teamArm[1]),executionCommands=commands(executionArm[1]),projectCommands=commands(projectArm[1]);
  const handler=main.match(/macro_rules! model_native_handlers[\s\S]*?=> \{\s*tauri::generate_handler!\[([\s\S]*?)\]\s*\};\s*\}/);
  const teamHandlers=main.match(/macro_rules! team_native_handlers[\s\S]*?=> \{\s*model_native_handlers!\(([\s\S]*?)\)\s*\};\s*\}/);
  const executionHandlers=main.match(/macro_rules! execution_native_handlers[\s\S]*?=> \{\s*team_native_handlers!\(([\s\S]*?)\)\s*\};\s*\}/);
  const projectHandlers=main.match(/#\[cfg\(all\(\s*not\(feature = "native-project-worker-product"\),\s*not\(feature = "native-workspace-combined"\),\s*any\(\s*all\(feature = "native-project-product", target_os = "linux"\),\s*all\(feature = "native-windows-project-product", target_os = "windows"\)\s*\)\s*\)\)\]\s+let builder = builder\.invoke_handler\(execution_native_handlers!\(([\s\S]*?)\)\);/);
  const normalHandlers=main.match(/#\[cfg\(not\(feature = "native-model-runtime"\)\)\]\s+let builder = builder\.invoke_handler\(tauri::generate_handler!\[([\s\S]*?)\]\);/);
  assert.ok(handler && teamHandlers && executionHandlers && projectHandlers && normalHandlers,"exact shared and project handler registry missing");
  assert.match(main,/#\[cfg\(all\(\s*feature = "native-team-execution-product",\s*not\(feature = "native-project-product"\),\s*not\(feature = "native-windows-project-product"\),\s*not\(feature = "native-macos-project-metadata"\),\s*not\(feature = "native-team-wave-product"\)\s*\)\)\]\s+let builder = builder\.invoke_handler\(execution_native_handlers!\(\)\);/);
  assert.match(build,/!linux_project\s*\|\| \(team_execution_product\s*&& target.as_deref\(\) == Some\("linux"\)\)/);
  assert.match(build,/!windows_project\s*\|\| \(team_execution_product\s*&& target.as_deref\(\) == Some\("windows"\)\)/);
  assert.match(build,/!linux_project \|\| !windows_project/);
  assert.match(build,/let project_product = linux_project \|\| windows_project;/);
  assert.match(build,/!mac_metadata\s*\|\| \(!project_product/);
  assert.match(read("Cargo.toml"),/^native-windows-project-product = \["native-team-execution-product", "native-windows-project-chooser-rehearsal"\]$/m);
  assert.match(main,/let project_ready = project.is_some_and\(\|owner\| owner.ready\(\)\);\s*if project_ready \{[\s\S]*?#\[cfg\(any\(target_os = "linux", target_os = "windows"\)\)\]\s*caps.insert\("projectReadOnly".into\(\), true.into\(\)\);\s*#\[cfg\(all\(feature = "native-windows-project-product", target_os = "windows"\)\)\]\s*caps.insert\("projectOwnedArea".into\(\), true.into\(\)\);\s*#\[cfg\(target_os = "macos"\)\]\s*caps.insert\("projectMetadata".into\(\), true.into\(\)\);/);
  assert.match(main,/if !project_ready \{[\s\S]*?for key in \[\s*"projectTaskExecution",\s*"projectTaskSetupAllowed",\s*"projectTaskRunIdle",\s*"projectTaskMutationBlocked",\s*"projectTaskReactivationAllowed"\s*,?\s*\][\s\S]*?caps.remove\(key\)/);
  assert.equal(main.match(/"projectOwnedArea"/g)?.length,1);
  assert.match(build,/!project_product \|\| !project_rehearsal/);
  assert.match(read("Cargo.toml"),/^native-project-product = \["native-team-execution-product", "dep:pixh-project"\]$/m);
  assert.match(main,/#\[cfg\(all\([\s\S]*?feature = "native-team-product",[\s\S]*?not\(feature = "native-team-execution-product"\)[\s\S]*?\)\)\]\s+let builder = builder\.invoke_handler\(team_native_handlers!\(\)\);/);
  assert.match(main,/#\[cfg\(all\(\s*feature = "native-model-runtime",\s*not\(feature = "native-team-product"\),\s*not\(feature = "native-model-discovery"\),\s*not\(feature = "native-plugin-management"\),\s*not\(feature = "native-lsp-reviewed-host"\),\s*not\(feature = "native-anthropic-model-runtime"\)\s*\)\)\]\s+let builder = builder\.invoke_handler\(model_native_handlers!\(\)\);/);
  const names=block=>block.replace(/\$\(\$extra\),\*/g,"").replace(/\$\(,\$extra\)\*/g,"").split(",").map(name=>name.trim()).filter(Boolean).map(name=>name.replace(/^(?:model_host::(?:team_host::|team_execution_host::)?|native_project::)/,""));
  const nativeCommands=names(handler[1]), nativeTeam=names(teamHandlers[1]);
  const teamExpected=["get_team_catalog_setup","enable_team_catalog","get_team_catalog_capabilities","read_team_catalog","edit_team_catalog"];
  const executionExpected=["get_team_execution_setup","enable_team_execution_setup","read_team_member_profiles","bind_team_member_profile","send_team_task","read_team_execution","cancel_team_task","review_team_result","prior_team_candidates","reconcile_prior_team"];
  const projectExpected=["choose_project_root","get_project_grant","list_project_directory","read_project_text","revoke_project_grant"];
  assert.deepEqual(projectCommands,projectExpected);
  assert.deepEqual(names(projectHandlers[1]),projectExpected);
  assert.deepEqual(normalCommands,["get_snapshot","queue_run","request_cancel","create_workspace","select_workspace","read_transcript","append_user_message"]);
  assert.deepEqual(names(normalHandlers[1]),normalCommands);
  assert.deepEqual([...executionCommands].sort(),[...executionExpected].sort());
  assert.deepEqual([...names(executionHandlers[1])].sort(),[...executionExpected].sort());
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
  const executionOverlay=json("tauri.team-execution-product-overlay.json");
  assert.deepEqual(executionOverlay.app.security.capabilities,[...teamOverlay,"pixh-team-execution-product"]);
  const projectOverlay=json("tauri.project-product-overlay.json");
  assert.deepEqual(projectOverlay.app.security.capabilities,[...executionOverlay.app.security.capabilities,"pixh-project-product"]);
  const baseAssets=json("tauri.conf.json").build.frontendDist;
  const teamAssets=json("tauri.team-product-overlay.json").build.frontendDist;
  assert.deepEqual(teamAssets,baseAssets,"team overlay must preserve exact branded frontend assets");
  assert.deepEqual(executionOverlay.build.frontendDist,teamAssets);
  assert.deepEqual(projectOverlay.build.frontendDist,teamAssets);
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
  assert.deepEqual([...new Set(granted(base))].sort(),normalCommands.map(permission).sort());
  assert.deepEqual([...new Set(granted(overlay))].sort(), modelCommands.map(permission).sort());
  assert.deepEqual([...new Set(granted(teamOverlay))].sort(), [...modelCommands,...extraTeamCommands].map(permission).sort());
  assert.deepEqual([...new Set(granted(executionOverlay.app.security.capabilities))].sort(),[...modelCommands,...extraTeamCommands,...executionCommands].map(permission).sort());
  const allCommands=[...modelCommands,...extraTeamCommands,...executionCommands,...projectCommands];
  assert.equal(new Set(allCommands).size,allCommands.length);
  assert.deepEqual([...new Set(granted(projectOverlay.app.security.capabilities))].sort(),allCommands.map(permission).sort());
  assert.deepEqual(json("capabilities/pixh-project-product.json").permissions,projectExpected.map(permission));
  for(const command of projectExpected){
    assert.equal(commands(build.slice(normalArm.index+normalArm[0].length)).includes(command),false);
    for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-project-product.json") {
      const expectedMacMetadata = name==="pixh-macos-project-metadata.json" && command!=="read_project_text";
      assert.equal(json(`capabilities/${name}`).permissions.includes(permission(command)),expectedMacMetadata,name);
    }
  }
  assert.match(build,/if project_product \{\s*include_str!\("tauri.project-product-overlay.json"\)/);
  assert.match(build,/!overlay.contains\("pixh-project-product"\)/);
  for(const command of executionExpected){for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-team-execution-product.json")assert.equal(json(`capabilities/${name}`).permissions.includes(permission(command)),false,name);}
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

test("actual injected product bridges admit only exact lifecycle, disconnect, purge, transport and project payloads", async () => {
  const main=read("src/main.rs");
  const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
  const model=main.match(/fn model_bridge\(\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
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
  const executionReplacement=main.match(/let execution_replacement\s*=\s*r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(executionReplacement);
  const executionScript=modelScript.replace(" : null;",teamReplacement).replace(" : null;",executionReplacement);
  const execution=instantiate(executionScript);
  const executionPayloads=[["get_team_execution_setup",{}],["enable_team_execution_setup",{expectedRevision:2}],
    ["read_team_member_profiles",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2}],
    ["bind_team_member_profile",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,memberId:"1",memberRevision:2,
      expectedBindingRevision:null,expectedProviderCatalogRevision:3,profileId:"1",profileRevision:2}],
    ["send_team_task",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,taskId:"3",bindingRevision:2}],
    ["read_team_execution",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,taskId:"3"}],
    ["cancel_team_task",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,taskId:"3",runId:"4"}],
    ["review_team_result",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,taskId:"3",runId:"4",resultId:"5",accept:true}],
    ["prior_team_candidates",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2}],
    ["reconcile_prior_team",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,taskId:"3",runId:"4"}]];
  for(const [name,payload] of executionPayloads){
    await assert.rejects(normal.bridge.invoke(name,payload));
    await assert.rejects(product.bridge.invoke(name,payload));
    await assert.rejects(team.bridge.invoke(name,payload));
    await assert.rejects(execution.bridge.invoke(name,{...payload,approved:true}));
    await execution.bridge.invoke(name,payload);
  }
  assert.deepEqual(execution.calls,executionPayloads);
  const waveReplacement=main.match(/fn team_wave_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(waveReplacement);
  const wave=instantiate(executionScript.replace(" : null;",waveReplacement));
  const wavePayloads=[
    ["send_team_wave",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,tasks:[{taskId:"3",bindingRevision:2}]}],
    ["read_team_wave",{workspaceId:"1",workspaceEpoch:"1",expectedRevision:2,taskIds:["3"]}]
  ];
  for(const [name,payload] of wavePayloads){
    await assert.rejects(execution.bridge.invoke(name,payload));
    await assert.rejects(wave.bridge.invoke(name,{...payload,approved:true}));
    await wave.bridge.invoke(name,payload);
  }
  assert.deepEqual(wave.calls,wavePayloads);
  assert.equal(normal.calls.length,0);
  assert.equal(product.calls.length,4);
  const projectReplacement=main.match(/#\[cfg\(any\(\s*all\(feature = "native-project-product", target_os = "linux"\),\s*all\(feature = "native-windows-project-product", target_os = "windows"\),\s*all\(feature = "native-macos-project-metadata", target_os = "macos"\)\s*\)\)\]\s*fn project_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(projectReplacement);
  assert.equal(executionScript.split(" : null;").length,2);
  assert.match(main,/#\[cfg\(any\(\s*all\(feature = "native-project-product", target_os = "linux"\),\s*all\(feature = "native-windows-project-product", target_os = "windows"\),\s*all\(feature = "native-macos-project-metadata", target_os = "macos"\)\s*\)\)\]\s*let script = project_bridge\(script\);/);
  const project=instantiate(executionScript.replace(" : null;",projectReplacement));
  const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:2},grant={...scope,grantId:"22"},path={...grant,components:["src","main.rs"]};
  const projectPayloads=[["choose_project_root",scope],["get_project_grant",scope],["list_project_directory",path],["read_project_text",path],["revoke_project_grant",grant]];
  const oldCounts=[normal,product,team,execution].map(x=>x.calls.length);
  for(const [name,payload] of projectPayloads){
    for(const old of [normal,product,team,execution])await assert.rejects(old.bridge.invoke(name,payload));
    for(const extra of [{approved:true},{rootPath:"/not-a-real-path"},{path:"/not-a-real-path"},{transport:"local-loopback-anonymous"},{credential:"synthetic"}])
      await assert.rejects(project.bridge.invoke(name,{...payload,...extra}));
    for(const key of Object.keys(payload)){
      const incomplete={...payload};delete incomplete[key];await assert.rejects(project.bridge.invoke(name,incomplete));
    }
    await project.bridge.invoke(name,payload);
  }
  await assert.rejects(project.bridge.invoke("write_project_text",path));
  await assert.rejects(project.bridge.invoke("execute_project_command",grant));
  assert.deepEqual([normal,product,team,execution].map(x=>x.calls.length),oldCounts);
  assert.deepEqual(project.calls,projectPayloads);
  // Native model transport is optional for old callers, present only on
  // create/activation and exact enum strings. It must survive each real
  // injected bridge composition, not merely the higher-level UI adapter.
  const create={expectedCatalogRevision:3,endpoint:"https://example.invalid/v1/chat/completions",model:"fixture",mode:"anonymous",credential:null};
  const listing={expectedCatalogRevision:3,endpoint:create.endpoint,listing:"https://example.invalid/v1/models",transport:"public-https",credential:null};
  await assert.rejects(normal.bridge.invoke("list_provider_models",listing));
  for(const variant of [product,team,execution,project]){
    await assert.rejects(variant.bridge.invoke("list_provider_models",{...listing,approved:true}));
    await variant.bridge.invoke("list_provider_models",listing);
    assert.deepEqual(variant.calls.at(-1),["list_provider_models",listing]);
  }
  const activate={expectedCatalogRevision:3,profileId:"1",profileRevision:3,credential:null};
  for(const [name,payload] of [["create_provider_profile",create],["activate_provider_profile",activate]]){
    await assert.rejects(normal.bridge.invoke(name,payload));
    await assert.rejects(normal.bridge.invoke(name,{...payload,transport:"public-https"}));
    for(const variant of [product,team,execution,project]){
      const count=variant.calls.length;
      for(const bad of [null,"unsupported",true])await assert.rejects(variant.bridge.invoke(name,{...payload,transport:bad}));
      await assert.rejects(variant.bridge.invoke(name,{...payload,transport:"public-https",approved:true}));
      await variant.bridge.invoke(name,payload);
      for(const transport of ["public-https","local-loopback-anonymous"])await variant.bridge.invoke(name,{...payload,transport});
      assert.deepEqual(variant.calls.slice(count),[[name,payload],[name,{...payload,transport:"public-https"}],[name,{...payload,transport:"local-loopback-anonymous"}]]);
      await assert.rejects(variant.bridge.invoke("forget_provider_credential",{...activate,transport:"public-https"}));
    }
  }
  const previewPayload={settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]},text:"fixture"};
  await assert.rejects(normal.bridge.invoke("preview_purge_settings",previewPayload));
  for(const variant of [product,team,execution,project]){
    const count=variant.calls.length;
    for(const invalid of [{settings:previewPayload.settings},{text:"fixture"},{...previewPayload,approved:true},{...previewPayload,credential:"fixture"},{...previewPayload,workspaceId:"1"}])
      await assert.rejects(variant.bridge.invoke("preview_purge_settings",invalid));
    await variant.bridge.invoke("preview_purge_settings",previewPayload);
    assert.deepEqual(variant.calls.slice(count),[["preview_purge_settings",previewPayload]]);
  }
  const windowPayload={workspaceId:"1",workspaceEpoch:"7",expectedRevision:2,beforeRevision:null,limit:100};
  await assert.rejects(normal.bridge.invoke("read_transcript_window",windowPayload));
  for(const variant of [product,team,execution,project]){
    const count=variant.calls.length;
    await assert.rejects(variant.bridge.invoke("read_transcript_window",{...windowPayload,approved:true}));
    const {beforeRevision,...missing}=windowPayload;
    await assert.rejects(variant.bridge.invoke("read_transcript_window",missing));
    await variant.bridge.invoke("read_transcript_window",windowPayload);
    await variant.bridge.invoke("read_transcript_window",{...windowPayload,beforeRevision:1});
    assert.deepEqual(variant.calls.slice(count),[["read_transcript_window",windowPayload],["read_transcript_window",{...windowPayload,beforeRevision:1}]]);
  }
  assert.equal(normal.calls.length,0);
});

test("isolated discovery command uses only exact feature overlay and four renderer input keys", async () => {
  const build=read("build.rs"), main=read("src/main.rs");
  assert.match(build,/if model_discovery \{\s*include_str!\("tauri.model-discovery-overlay.json"\)/);
  assert.match(build,/!model_discovery[\s\S]*?native model discovery requires its isolated model-only configuration/);
  assert.match(build,/else if model_discovery \{\s*model_manifest_commands!\("discover_provider_models"\)/);
  assert.match(main,/#\[cfg\(all\(\s*feature = "native-model-discovery",\s*not\(feature = "native-workspace-combined"\)\s*\)\)\]\s*let builder = builder.invoke_handler\(model_native_handlers!\(\s*model_host::discovery::discover_provider_models\s*\)\);/);
  assert.match(read("Cargo.toml"),/^native-model-discovery = \["native-model-runtime", "pixh-runtime\/native-model-discovery"\]$/m);
  assert.deepEqual(json("tauri.model-discovery-overlay.json").app.security.capabilities,
    [...json("tauri.model-runtime-overlay.json").app.security.capabilities,"pixh-model-discovery"]);
  assert.deepEqual(json("capabilities/pixh-model-discovery.json").permissions,["allow-discover-provider-models"]);
  assert.deepEqual(json("capabilities/pixh-model-discovery.json").windows,["main"]);
  for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-model-discovery.json")
    assert.equal(json("capabilities/"+name).permissions.includes("allow-discover-provider-models"),false);
  const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
  const model=main.match(/fn model_bridge\(\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const discovery=main.match(/let discovery_replacement\s*=\s*r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(base&&model&&discovery);
  const tail="command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
  const modelScript=base.replace(tail,model);
  const calls=[];
  const make=script=>{
    const window={__TAURI__:{core:{invoke:(command,payload)=>{calls.push([command,payload]);return Promise.resolve({});}}}};window.top=window;
    runInNewContext(script,{window});return window.pixhHost;
  };
  const normal=make(base),product=make(modelScript),isolated=make(modelScript.replace(" : null;",discovery));
  const payload={expectedCatalogRevision:3,profileId:"1",profileRevision:3,destination:"https://example.invalid/models"};
  await assert.rejects(normal.invoke("discover_provider_models",payload));
  await assert.rejects(product.invoke("discover_provider_models",payload));
  for(const extra of [{approved:true},{credential:"synthetic"},{model:"fixture"}])
    await assert.rejects(isolated.invoke("discover_provider_models",{...payload,...extra}));
  assert.equal(calls.length,0);
  await isolated.invoke("discover_provider_models",payload);
  assert.deepEqual(calls,[["discover_provider_models",payload]]);
});

test("explicit Anthropic native bridge, manifest and permissions admit only exact separate protocol commands", async () => {
  const build=read("build.rs"), main=read("src/main.rs");
  const names=["get_protocol_model_setup","migrate_protocol_model_storage","enable_protocol_model_runtime",
    "get_protocol_provider_profiles","migrate_protocol_provider_profiles","create_protocol_provider_profile",
    "set_protocol_provider_state","activate_protocol_provider_profile","disconnect_protocol_provider_profile",
    "send_protocol_model_message","read_protocol_model_run_status","cancel_protocol_model_run","close_prior_protocol_model_run"];
  const manifest=build.match(/else if anthropic_runtime \{\s*model_manifest_commands!\(([\s\S]*?)\)\s*\}/);
  const handler=main.match(/#\[cfg\(feature = "native-anthropic-model-runtime"\)\]\s*let builder = builder\.invoke_handler\(model_native_handlers!\(([\s\S]*?)\)\);/);
  assert.ok(manifest&&handler);
  assert.deepEqual(commands(manifest[1]),names);
  assert.deepEqual(handler[1].split(",").map(x=>x.trim()).filter(Boolean).map(x=>x.replace("model_host::protocol_host::","")),names);
  assert.deepEqual(json("tauri.model-protocol-overlay.json").app.security.capabilities,[...json("tauri.model-runtime-overlay.json").app.security.capabilities,"pixh-model-protocol"]);
  const acl=json("capabilities/pixh-model-protocol.json");
  assert.deepEqual(acl.windows,["main"]);
  assert.deepEqual(acl.permissions,names.map(permission));
  for(const name of readdirSync(new URL("capabilities/",native)))if(name.endsWith(".json")&&name!=="pixh-model-protocol.json"){
    for(const command of names) assert.equal(json("capabilities/"+name).permissions.includes(permission(command)),false,name);
  }
  const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
  const model=main.match(/fn model_bridge\(\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const protocol=main.match(/fn model_protocol_bridge[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  assert.ok(base&&model&&protocol);
  const tail="command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
  const modelScript=base.replace(tail,model);
  const calls=[];
  const make=script=>{
    const window={__TAURI__:{core:{invoke:(command,payload)=>{calls.push([command,payload]);return Promise.resolve({});}}}};
    window.top=window; runInNewContext(script,{window}); return window.pixhHost;
  };
  const normal=make(base),product=make(modelScript),isolated=make(modelScript.replace(" : null;",protocol));
  const expectedRevision=3,expectedCatalogRevision=4,profileId="1",profileRevision=2;
  const ver={expectedRevision,expectedCatalogRevision,profileId,profileRevision};
  const scope={expectedRevision,workspaceId:"1",workspaceEpoch:"2"};
  const payloads=[{}, {expectedRevision}, {expectedRevision},{expectedRevision},{expectedRevision,expectedCatalogRevision},
    {expectedRevision,expectedCatalogRevision,destination:"https://example.invalid/v1/messages",model:"fixture"},
    {...ver,state:"enabled"},{...ver,credential:"fixture"},{...ver},
    {...scope,...ver,userMessageId:"3",maxTokens:128},{...scope,userMessageId:"3"},{...scope,runId:"4"},{...scope,runId:"4",userMessageId:"3"}];
  for(let i=0;i<names.length;i++){
    await assert.rejects(normal.invoke(names[i],payloads[i]));
    await assert.rejects(product.invoke(names[i],payloads[i]));
    await assert.rejects(isolated.invoke(names[i],{...payloads[i],approved:true}));
    await isolated.invoke(names[i],payloads[i]);
  }
  assert.deepEqual(calls,names.map((name,i)=>[name,payloads[i]]));
});
