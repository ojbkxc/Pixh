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

function fixture(settings, preview) {
  const fields = {}, writes = [], requests = [];
  const $ = id => fields[id] ??= {
    text: "",
    focus() {},
    get value() { return this.text ?? ""; },
    set value(value) { this.text = value.replace(/\r\n?/g, "\n"); },
  };
  const bridge = createBridge({async invoke(command, payload) {
    if (command === "get_purge_settings") return {settings};
    if (command === "preview_purge_settings") {
      requests.push(structuredClone(payload));
      return preview;
    }
    assert.equal(command, "set_purge_settings");
    writes.push(structuredClone(payload.settings));
    return payload;
  }});
  const scope = {
    $, bridge, view:"settings", snapshot: {capabilities: {modelSetup: true}}, bridgeBusy: false, bridgeUncertain: false,
  };
  const view = vm.runInNewContext(app.slice(start, end + 2) + "\ncreatePurgeView()", scope);
  return {view, $, writes, requests, scope};
}

test("preview uses only the unsaved draft and explicit sample, never saves or reads a conversation", async () => {
  const {view, $, writes, requests, scope} = fixture(original, {
    text:"<b>example</b>\n\ndraft", rewrites:1, presetInjected:true,
  });
  await view.refresh();
  assert.equal($("purge-preview").disabled, true);
  $("purge-enabled").checked = true;
  $("purge-preset").value = "draft";
  $("purge-position").value = "tail";
  $("purge-rules").value = "test => <b>example</b>";
  $("purge-sample").value = "test";
  $("purge-sample").oninput();
  assert.equal($("purge-preview").disabled, false);
  await $("purge-preview").onclick();
  assert.deepEqual(requests, [{text:"test",settings:{
    enabled:true, presetPosition:"tail", presetText:"draft",
    rewriteRules:[{from:"test",to:"<b>example</b>",enabled:true}],
  }}]);
  assert.equal($("purge-result").value, "<b>example</b>\n\ndraft");
  assert.equal($("purge-preview-output").hidden, false);
  assert.match($("purge-preview-status").textContent, /改写 1 处/);
  scope.view = "chat";
  view.update();
  assert.equal($("purge-sample").value, "");
  assert.equal($("purge-result").value, "");
  assert.deepEqual(writes, []);
});

test("a late preview cannot reappear after a draft edit or clearing the sample", async () => {
  for (const change of ["edit", "clear"]) {
    let finish;
    const {view, $, requests} = fixture(original, new Promise(resolve => { finish = resolve; }));
    await view.refresh();
    $("purge-sample").value = "test";
    $("purge-sample").oninput();
    const pending = $("purge-preview").onclick();
    assert.equal(requests.length, 1);
    assert.equal($("purge-preview").disabled, true);
    if (change === "clear") $("purge-clear").onclick();
    else {
      $("purge-preset").value = "another";
      $("purge-preset").oninput();
    }
    finish({text:"old",rewrites:0,presetInjected:false});
    await pending;
    assert.equal($("purge-preview-output").hidden, true);
    assert.equal($("purge-result").value, "");
    assert.equal($("purge-preview-status").hidden, true);
    assert.equal($("purge-sample").value, change === "clear" ? "" : "test");
  }
});

test("late governance readback cannot expose sample text after leaving settings or uncertain native state",async()=>{
  for(const trigger of ["view","uncertain"]){
    let finish;
    const {view,$,scope,writes,requests}=fixture(original,new Promise(resolve=>{finish=resolve}));
    await view.refresh();
    $("purge-sample").value="test";$("purge-sample").oninput();
    const pending=$("purge-preview").onclick();assert.equal(requests.length,1);
    if(trigger==="view")scope.view="native-chat";else scope.bridgeUncertain=true;
    view.update();
    finish({text:"provisional",rewrites:0,presetInjected:false});
    await pending;
    assert.equal($("purge-sample").value,"");assert.equal($("purge-result").value,"");
    assert.equal($("purge-preview-output").hidden,true);assert.deepEqual(writes,[]);
  }
});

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
  for (const op of ["get", "set", "preview"]) {
    const command = op + "_purge_settings";
    const permission = "allow-" + command.replaceAll("_", "-");
    assert.ok(product.includes('"' + command + '"'));
    assert.ok(permissions("pixh-model").includes(permission));
    assert.ok(!permissions("pixh-main").includes(permission));
    assert.ok(source("src/main.rs").includes("model_host::" + command));
  }
});
