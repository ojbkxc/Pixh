import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import vm from "node:vm";
import {createBridge} from "./bridge.mjs";

const app = readFileSync(new URL("./app.mjs", import.meta.url), "utf8");
const start = app.indexOf("function createPurgeView(){");
const end = app.indexOf("\n}\n", start);
assert.ok(start >= 0 && end > start);

const original = {
  enabled: false, presetPosition: "head", presetText: "one\r\ntwo",
  rewriteRules: [
    {from: "a => b", to: "  spaces  ", enabled: false},
    {from: "line\nbreak", to: "first\r\nsecond", enabled: true},
  ],
};

function fixture(settings) {
  const fields = {}, writes = [];
  const $ = id => fields[id] ??= {
    get value() { return this.text ?? ""; },
    set value(value) { this.text = value.replace(/\r\n?/g, "\n"); },
  };
  const bridge = createBridge({async invoke(command, payload) {
    if (command === "get_purge_settings") return {settings};
    assert.equal(command, "set_purge_settings");
    writes.push(structuredClone(payload.settings));
    return payload;
  }});
  const view = vm.runInNewContext(app.slice(start, end + 2) + "\ncreatePurgeView()", {
    $, bridge, snapshot: {capabilities: {modelSetup: true}}, bridgeBusy: false, bridgeUncertain: false,
  });
  return {view, $, writes};
}

test("changing position or preset preserves exact unedited settings across saves", async () => {
  const {view, $, writes} = fixture(original);
  await view.refresh();
  assert.equal($("purge-preset").value, "one\ntwo");
  $("purge-position").value = "tail";
  await $("purge-save").onclick();
  $("purge-preset").value = "updated";
  await $("purge-save").onclick();
  assert.deepEqual(writes, [
    {...original, presetPosition: "tail"},
    {...original, presetPosition: "tail", presetText: "updated"},
  ]);
});

test("edited rule text still requires parsing and updates the readback baseline", async () => {
  const {view, $, writes} = fixture(original);
  await view.refresh();
  $("purge-rules").value = "missing delimiter";
  await $("purge-save").onclick();
  assert.equal(writes.length, 0);
  $("purge-rules").value = "old => new";
  await $("purge-save").onclick();
  $("purge-enabled").checked = true;
  await $("purge-save").onclick();
  const edited = {...original, rewriteRules: [{from: "old", to: "new", enabled: true}]};
  assert.deepEqual(writes, [edited, {...edited, enabled: true}]);
});

test("failed settings read cannot overwrite native settings with empty controls", async () => {
  const {view, $, writes} = fixture(null);
  await view.refresh();
  assert.equal($("purge-save").disabled, true);
  $("purge-position").value = "head";
  $("purge-enabled").checked = false;
  await $("purge-save").onclick();
  assert.equal(writes.length, 0);
});

test("settings IPC is registered in the explicit product capability only", () => {
  const source = path => readFileSync(new URL("./src-tauri/" + path, import.meta.url), "utf8");
  const build = source("build.rs");
  const modelManifest = build.match(/macro_rules! model_manifest_commands[\s\S]*?=> \{\s*&\[([\s\S]*?)\]\s*\};\s*\}/);
  assert.ok(modelManifest, "explicit model product manifest missing");
  const product = modelManifest[1];
  const permissions = name => JSON.parse(source("capabilities/" + name + ".json")).permissions;
  for (const op of ["get", "set"]) {
    const command = op + "_purge_settings";
    const permission = "allow-" + command.replaceAll("_", "-");
    assert.ok(product.includes('"' + command + '"'));
    assert.ok(permissions("pixh-model").includes(permission));
    assert.ok(!permissions("pixh-main").includes(permission));
    assert.ok(source("src/main.rs").includes("model_host::" + command));
  }
});
