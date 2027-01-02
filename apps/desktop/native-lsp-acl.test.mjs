import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync,readdirSync} from "node:fs";
import {runInNewContext} from "node:vm";
const native=new URL("./src-tauri/",import.meta.url),read=p=>readFileSync(new URL(p,native),"utf8"),json=p=>JSON.parse(read(p));
const commands=["get_native_lsp_status","start_native_lsp","choose_native_lsp_document","query_native_lsp_hover","stop_native_lsp"];
const permission=n=>"allow-"+n.replaceAll("_","-");
test("explicit Linux LSP feature has exact separate overlay, manifest, native owner and no extra ACL",()=>{
 const build=read("build.rs"),main=read("src/main.rs"),host=read("src/host.rs");
 const arm=build.match(/else if lsp_reviewed \{\s*model_manifest_commands!\(([\s\S]*?)\)\s*\} else/);
 const handler=main.match(/#\[cfg\(all\(feature = "native-lsp-reviewed-host", target_os = "linux"\)\)\]\s*let builder = builder\.invoke_handler\(model_native_handlers!\(([\s\S]*?)\)\);/);
 assert.ok(arm&&handler);
 assert.deepEqual([...arm[1].matchAll(/"([a-z_]+)"/g)].map(x=>x[1]),commands);
 assert.deepEqual([...handler[1].matchAll(/native_lsp::([a-z_]+)/g)].map(x=>x[1]),commands);
 const model=json("tauri.model-runtime-overlay.json").app.security.capabilities;
 assert.deepEqual(json("tauri.lsp-reviewed-host-overlay.json").app.security.capabilities,[...model,"pixh-lsp-reviewed-host"]);
 assert.ok(!json("tauri.conf.json").app.security.capabilities.includes("pixh-lsp-reviewed-host"));
 const cap=json("capabilities/pixh-lsp-reviewed-host.json");
 assert.deepEqual(cap.windows,["main"]);assert.equal(cap.remote,undefined);
 assert.deepEqual(cap.permissions,commands.map(permission));
 for(const f of readdirSync(new URL("capabilities/",native)))if(f.endsWith(".json")&&f!=="pixh-lsp-reviewed-host.json")assert.ok(commands.every(c=>!json("capabilities/"+f).permissions.includes(permission(c))));
 assert.match(build,/!lsp_reviewed\s*\|\|\s*\(model_runtime[\s\S]*?!model_discovery[\s\S]*?!plugin_management[\s\S]*?!team_product[\s\S]*?!project_product[\s\S]*?target.as_deref\(\) == Some\("linux"\)/);
 assert.match(build,/include_str!\("tauri.lsp-reviewed-host-overlay.json"\)/);
 assert.match(build,/!overlay.contains\("pixh-lsp-reviewed-host"\)/);
 assert.match(host,/self\.lsp\.ready\(\)/);
 assert.match(main,/host\.lsp\.begin_shutdown\(\)/);
 assert.match(main,/&& lsp_closed/);
});
test("actual injected LSP bridge accepts only scope and cursor keys, never renderer paths or approvals",async()=>{
 const main=read("src/main.rs");
 const base=main.match(/const BRIDGE: &str = r#"([\s\S]+?)"#;/)?.[1];
 const model=main.match(/fn model_bridge\(\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
 const lsp=main.match(/fn lsp_bridge\(script: String\) -> String \{[\s\S]*?let replacement = r#"([\s\S]+?)"#;/)?.[1];
 assert.ok(base&&model&&lsp);
 const tail="command === 'append_user_message' ? ['workspaceId','workspaceEpoch','expectedRevision','text'] : null;";
 function make(script){const calls=[],window={__TAURI__:{core:{invoke:(c,p)=>{calls.push([c,p]);return Promise.resolve({fixture:true})}}}};window.top=window;runInNewContext(script,{window});return{calls,api:window.pixhHost};}
 const ordinary=make(base.replace(tail,model)),candidate=make(base.replace(tail,model).replace(" : null;",lsp));
 const scope={workspaceId:"1",workspaceEpoch:"2",expectedRevision:3},session={...scope,sessionId:"4"};
 const payloads=[[commands[0],{}],[commands[1],scope],[commands[2],session],[commands[3],{...session,line:0,character:4}],[commands[4],session]];
 for(const [c,p] of payloads){
  await assert.rejects(ordinary.api.invoke(c,p));
  for(const extra of [{path:"/no"},{approved:true},{program:"/no"},{args:["--bad"]},{env:{SECRET:"no"}},{text:"not authorized"},{method:"workspace/executeCommand"}])
    await assert.rejects(candidate.api.invoke(c,{...p,...extra}));
  for(const key of Object.keys(p)){const missing={...p};delete missing[key];await assert.rejects(candidate.api.invoke(c,missing));}
  await candidate.api.invoke(c,p);
 }
 assert.deepEqual(candidate.calls,payloads);assert.equal(ordinary.calls.length,0);
 for(const c of ["execute_lsp_command","restart_lsp","send_lsp_request","set_lsp_executable"])await assert.rejects(candidate.api.invoke(c,{}));
});
