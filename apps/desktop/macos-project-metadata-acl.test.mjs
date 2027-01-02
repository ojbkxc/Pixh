import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source=(path)=>readFileSync(new URL(path,import.meta.url),"utf8");
const main=source("./src-tauri/src/main.rs");
const build=source("./src-tauri/build.rs");
const expected=["choose_project_root","get_project_grant","list_project_directory","revoke_project_grant"].sort();

test("nondefault Mac metadata overlay, handler and native ACL grant no byte-read permission",()=>{
  const acl=JSON.parse(source("./src-tauri/capabilities/pixh-macos-project-metadata.json"));
  assert.deepEqual(acl.windows,["main"]);
  assert.deepEqual(acl.permissions.map(p=>p.replace(/^allow-/,"").replaceAll("-","_")).sort(),expected);
  const overlay=JSON.parse(source("./src-tauri/tauri.macos-project-metadata-overlay.json"));
  assert.deepEqual(overlay.app.security.capabilities,["pixh-main","pixh-transcript","pixh-model","pixh-team-product","pixh-team-execution-product","pixh-macos-project-metadata"]);
  const normal=JSON.parse(source("./src-tauri/tauri.conf.json"));
  assert.ok(!JSON.stringify(normal).includes("pixh-macos-project-metadata"));
  const feature=source("./src-tauri/Cargo.toml");
  assert.match(feature,/native-macos-project-metadata = \["native-team-execution-product", "native-macos-project-chooser-rehearsal"\]/);
  const handler=main.match(/#\[cfg\(all\(\s*feature = "native-macos-project-metadata",\s*target_os = "macos",\s*not\(feature = "native-workspace-combined"\)\s*\)\)\]\s*let builder = builder\.invoke_handler\(execution_native_handlers!\(([\s\S]*?)\)\);/);
  assert.ok(handler);
  assert.deepEqual([...handler[1].matchAll(/native_project::(\w+)/g)].map(m=>m[1]).sort(),expected);
  const manifest=build.match(/else if mac_metadata \{\s*execution_manifest_commands!\(([\s\S]*?)\)\s*\}/);
  assert.ok(manifest);
  assert.deepEqual([...manifest[1].matchAll(/"(\w+)"/g)].map(m=>m[1]).sort(),expected);
  assert.ok(!source("./src-tauri/src/native_macos_project_ipc.rs").includes("fn read_project_text"));
});

test("exact initialization script metadata branch refuses content commands before invoke",()=>{
  const raw=main.match(/fn project_bridge\([\s\S]*?let replacement = r#"([\s\S]*?)"#;/)?.[1];
  const removal=main.match(/let replacement = replacement\.replace\(\s*("(?:[^"\\]|\\.)*"),\s*""\s*,?\s*\);/)?.[1];
  assert.ok(raw&&removal);
  const removed=JSON.parse(removal);
  assert.equal(raw.split(removed).length,2);
  const metadata=raw.replace(removed,"");
  const allow=runInNewContext('command => command === "unrelated-test-anchor" ? [] '+metadata);
  for(const command of expected)assert.ok(Array.isArray(allow(command)));
  assert.equal(allow("read_project_text"),null);
  assert.equal(allow("arbitrary_unknown_command"),null);
  const linux=runInNewContext('command => command === "unrelated-test-anchor" ? [] '+raw);
  assert.ok(Array.isArray(linux("read_project_text")));
});
