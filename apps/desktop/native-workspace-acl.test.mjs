import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { runInNewContext } from "node:vm";

const native = new URL("./src-tauri/", import.meta.url);
const read = name => readFileSync(new URL(name, native), "utf8");
const json = name => JSON.parse(read(name));
const main = read("src/main.rs"), build = read("build.rs");
const permission = name => "allow-" + name.replaceAll("_", "-");
const commands = block => [...block.matchAll(/"([a-z][a-z0-9_]*)"/g)].map(x=>x[1]);
const handlerNames = block => block.replace(/\$\(,\$extra\)\*/g,"").split(",").map(x=>x.trim()).filter(Boolean).map(x=>x.split("::").at(-1));
const common = ["discover_provider_models","send_team_wave","read_team_wave"];
const plugins = ["get_plugin_inventory","open_plugin_management","import_plugin_offer","review_plugin_change","close_plugin_management"];
const project = ["choose_project_root","get_project_grant","list_project_directory","read_project_text","revoke_project_grant"];
const macProject = project.filter(x=>x!=="read_project_text");
const caps = ["pixh-main","pixh-transcript","pixh-model","pixh-model-discovery"];
const teamCaps = ["pixh-team-product","pixh-team-execution-product","pixh-team-wave-product"];
const modes = {
  linux:{target:"linux",extra:[...plugins,...project],capabilities:[...caps,"pixh-plugin-management",...teamCaps,"pixh-project-product"]},
  windows:{target:"windows",extra:project,capabilities:[...caps,...teamCaps,"pixh-project-product"]},
  macos:{target:"macos",extra:macProject,capabilities:[...caps,...teamCaps,"pixh-macos-project-metadata"]},
};

test("combined workspace exact per-platform feature, native registry and least-privilege overlay",()=>{
  const cargo=read("Cargo.toml");
  assert.match(cargo,/^native-workspace-combined = \[\]$/m);
  assert.match(cargo,/^native-workspace-linux = \["native-workspace-combined", "native-model-discovery", "native-plugin-management", "native-team-wave-product", "native-project-product"\]$/m);
  assert.match(cargo,/^native-workspace-windows = \["native-workspace-combined", "native-model-discovery", "native-team-wave-product", "native-windows-project-product"\]$/m);
  assert.match(cargo,/^native-workspace-macos = \["native-workspace-combined", "native-model-discovery", "native-team-wave-product", "native-macos-project-metadata"\]$/m);
  assert.ok(!/^default\s*=.*native-workspace/m.test(cargo));
  assert.match(build,/WorkspaceFeatures\s*\{[\s\S]*?\.validate\(target.as_deref\(\).unwrap_or\(""\)\)\s*\.expect\("invalid combined workspace feature composition"\)/);
  const manifest=build.match(/macro_rules! workspace_manifest_commands[\s\S]*?=> \{\s*execution_manifest_commands!\(([\s\S]*?)\)\s*\}/)?.[1];
  const handler=main.match(/macro_rules! workspace_native_handlers[\s\S]*?=> \{\s*execution_native_handlers!\(([\s\S]*?)\)\s*\}/)?.[1];
  assert.ok(manifest&&handler);
  assert.deepEqual(commands(manifest),common);
  assert.deepEqual(handlerNames(handler),common);
  const base=json("tauri.conf.json"), exactAssets=base.build.frontendDist;
  const oldCaps=json("tauri.team-execution-product-overlay.json").app.security.capabilities;
  const granted=ids=>ids.flatMap(id=>{
    const acl=json(`capabilities/${id}.json`);
    assert.deepEqual(acl.windows,["main"]);
    assert.equal(acl.remote,undefined);
    return acl.permissions;
  });
  for(const [name,mode] of Object.entries(modes)){
    const overlay=json(`tauri.workspace-${name}-overlay.json`);
    assert.deepEqual(overlay.build.frontendDist,exactAssets);
    assert.deepEqual(overlay.app.security.capabilities,mode.capabilities);
    const entry=new RegExp(`if workspace_${name} \\{\\s*workspace_manifest_commands!\\(([\\s\\S]*?)\\)\\s*\\}`);
    const match=build.match(entry)?.[1];
    assert.ok(match,name);
    assert.deepEqual(commands(match),mode.extra);
    const nativeHandler=new RegExp(`#\\[cfg\\(all\\(feature = "native-workspace-${name}", target_os = "${mode.target}"\\)\\)\\]\\s*let builder = builder\\.invoke_handler\\(workspace_native_handlers!\\(([\\s\\S]*?)\\)\\);`);
    const nativeMatch=main.match(nativeHandler)?.[1];
    assert.ok(nativeMatch,name);
    assert.deepEqual(handlerNames(nativeMatch),mode.extra);
    const actual=granted(mode.capabilities);
    const expected=[...granted(oldCaps),...[...common,...mode.extra].map(permission)];
    assert.equal(new Set(actual).size,actual.length,name);
    assert.deepEqual([...actual].sort(),[...expected].sort(),name);
    for(const cap of ["pixh-model-discovery","pixh-plugin-management","pixh-team-wave-product","pixh-project-product","pixh-macos-project-metadata"])
      assert.ok(!base.app.security.capabilities.includes(cap));
  }
  assert.equal(granted(modes.macos.capabilities).includes(permission("read_project_text")),false);
  for(const name of ["windows","macos"])for(const cmd of plugins)
    assert.equal(granted(modes[name].capabilities).includes(permission(cmd)),false);
  for(const name of ["execute_plugin","download_plugin","write_project_text","execute_project_command"])
    for(const mode of Object.values(modes))assert.equal(granted(mode.capabilities).includes(permission(name)),false);
});

test("actual combined initialization bridge preserves each exact scoped command and refuses unsupported features",async()=>{
  const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
  const model=main.match(/fn model_bridge\(\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const discovery=main.match(/let discovery_replacement\s*=\s*r#"([\s\S]+?)"#;/)?.[1];
  const plugin=main.match(/fn plugin_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const team=main.match(/let team_replacement\s*=\s*r#"([\s\S]+?)"#;/)?.[1];
  const execution=main.match(/let execution_replacement\s*=\s*r#"([\s\S]+?)"#;/)?.[1];
  const wave=main.match(/fn team_wave_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const projectReplacement=main.match(/fn project_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
  const removal=main.match(/let replacement = replacement\.replace\(\s*("(?:[^"\\]|\\.)*"),\s*""\s*,?\s*\);/)?.[1];
  assert.ok(base&&model&&discovery&&plugin&&team&&execution&&wave&&projectReplacement&&removal);
  const removed=JSON.parse(removal);
  assert.equal(projectReplacement.split(removed).length,2);
  const tail="command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
  function replace(script,anchor,replacement){
    assert.equal(script.split(anchor).length,2,"exact bridge tail");
    return script.replace(anchor,replacement);
  }
  const modelScript=replace(base,tail,model);
  const scope={workspaceId:"1",workspaceEpoch:"7",expectedRevision:2};
  const grant={...scope,grantId:"22"}, path={...grant,components:["src","main.rs"]};
  const sessionId="0".repeat(31)+"1",requestId="0".repeat(31)+"2";
  const payloads={
    discover_provider_models:{expectedCatalogRevision:3,profileId:"1",profileRevision:3,destination:"https://example.invalid/models"},
    send_team_wave:{...scope,tasks:[{taskId:"3",bindingRevision:2}]},
    read_team_wave:{...scope,taskIds:["3"]},
    choose_project_root:scope,get_project_grant:scope,list_project_directory:path,read_project_text:path,revoke_project_grant:grant,
    get_plugin_inventory:{},open_plugin_management:{},import_plugin_offer:{sessionId,sourceId:"fixture"},
    review_plugin_change:{sessionId,requestId,revision:"0",stateSha256:"a".repeat(64),action:"install",pluginId:"pixh.plugin.synthetic",expectedPreviousPackSha256:null,proposedNextPackSha256:"b".repeat(64)},
    close_plugin_management:{sessionId},
  };
  const all=[...common,...plugins,...project];
  const ordinaryCalls=[];
  const ordinaryWindow={__TAURI__:{core:{invoke:(cmd,payload)=>{ordinaryCalls.push([cmd,payload]);return Promise.resolve({});}}}};
  ordinaryWindow.top=ordinaryWindow;runInNewContext(modelScript,{window:ordinaryWindow});
  for(const name of all)await assert.rejects(ordinaryWindow.pixhHost.invoke(name,payloads[name]));
  assert.deepEqual(ordinaryCalls,[]);
  for(const [name,mode] of Object.entries(modes)){
    const calls=[];
    const window={__TAURI__:{core:{invoke:(cmd,payload)=>{calls.push([cmd,payload]);return Promise.resolve({fixture:true});}}}};
    window.top=window;
    const replacements=[discovery,...(name==="linux"?[plugin]:[]),team,execution,wave,name==="macos"?projectReplacement.replace(removed,""):projectReplacement];
    let script=modelScript;
    for(const replacement of replacements)script=replace(script," : null;",replacement);
    runInNewContext(script,{window});
    const api=window.pixhHost;
    const allowed=[...common,...mode.extra];
    for(const name of all){
      const payload=payloads[name];
      if(!allowed.includes(name)){await assert.rejects(api.invoke(name,payload));continue;}
      for(const extra of [{approved:true},{rootPath:"/synthetic"},{credential:"synthetic"},{projectOwnedArea:true},{fileBytes:[1]}])
        await assert.rejects(api.invoke(name,{...payload,...extra}));
      for(const key of Object.keys(payload)){const missing={...payload};delete missing[key];await assert.rejects(api.invoke(name,missing));}
      await api.invoke(name,payload);
    }
    for(const unknown of ["execute_plugin","download_plugin","write_project_text","execute_project_command"])
      await assert.rejects(api.invoke(unknown,grant));
    assert.deepEqual(calls,all.filter(x=>allowed.includes(x)).map(x=>[x,payloads[x]]),name);
  }
});
