import {createServer} from "node:http";
import {readFile} from "node:fs/promises";
import {fileURLToPath} from "node:url";
import assert from "node:assert/strict";
const playwrightModule=process.env.PIXH_TEST_PLAYWRIGHT_MODULE||"playwright";
const {chromium}=await import(playwrightModule);
const asset=new Map([["/","index.html"],["/index.html","index.html"],["/styles.css","styles.css"],["/app.mjs","app.mjs"],["/state.mjs","state.mjs"],["/bridge.mjs","bridge.mjs"]]);
const type={html:"text/html; charset=utf-8",css:"text/css; charset=utf-8",mjs:"text/javascript; charset=utf-8"};
const server=createServer(async(req,res)=>{const file=asset.get(req.url);if(req.method!=="GET"||!file){res.writeHead(404).end();return}try{const body=await readFile(new URL(file,import.meta.url));res.writeHead(200,{"content-type":type[file.split(".").at(-1)],"cache-control":"no-store"}).end(body)}catch{res.writeHead(500).end()}});
await new Promise((ok,fail)=>{server.once("error",fail);server.listen(0,"127.0.0.1",ok)});
const origin="http://127.0.0.1:"+server.address().port;
let browser;const opts={headless:true};
if(process.env.PIXH_TEST_CHROMIUM)opts.executablePath=process.env.PIXH_TEST_CHROMIUM;
try{
  browser=await chromium.launch(opts);
  const matrix=[[1280,800,"light"],[390,844,"dark"],[320,700,"light"]];
  for(const [width,height,colorScheme] of matrix){
    const context=await browser.newContext({viewport:{width,height},colorScheme});
    const page=await context.newPage();const errors=[],foreign=[];
    page.on("pageerror",()=>errors.push("page-error"));
    await page.route("**/*",route=>{const u=new URL(route.request().url());if(u.origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    const mobile=width<=720,nav=async(name)=>{if(mobile)await page.locator("#open-nav").click();await page.getByRole("button",{name,exact:true}).click()};
    await page.goto(origin);await page.getByText("今天想从哪里开始？").waitFor();
    assert.equal(await page.locator("#connection").textContent(),"本地原型");
    const fits=async()=>{assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true,"horizontal overflow")};await fits();
    if(mobile){await page.locator("#open-nav").focus();await page.keyboard.press("Enter");assert.equal(await page.locator("#open-nav").getAttribute("aria-expanded"),"true");assert.equal(await page.evaluate(()=>document.getElementById("main").inert),true);await page.locator("#close-nav").focus();await page.keyboard.press("Shift+Tab");assert.equal(await page.locator("#sidebar").getByRole("button",{name:"设置",exact:true}).evaluate(e=>document.activeElement===e),true);await page.keyboard.press("Tab");assert.equal(await page.evaluate(()=>document.activeElement.id),"close-nav");await page.keyboard.press("Escape");assert.equal(await page.locator("#open-nav").getAttribute("aria-expanded"),"false");assert.equal(await page.evaluate(()=>document.activeElement.id),"open-nav");}
    await page.locator("#prompt").fill("Actual local note <img src=x onerror=alert(1)>");
    await page.locator("#prompt").press("Control+Enter");
    await page.getByText("我的记录 · 未发送给模型").waitFor();assert.equal(await page.locator("#messages img").count(),0);
    await page.reload();await page.getByText("我的记录 · 未发送给模型").waitFor();assert.equal(await page.locator("#messages article").count(),1);
    await nav("团队任务");await page.locator("#task-title").fill("Review prototype");await page.locator("#task-owner").fill("Local owner");await page.getByRole("button",{name:"创建任务"}).click();
    const status=page.getByRole("combobox",{name:"任务状态：Review prototype · Local owner"});await status.selectOption("doing");assert.equal(await status.inputValue(),"doing");assert.equal(await status.evaluate(e=>document.activeElement===e),true);await fits();
    await nav("设置");await page.locator("#theme").selectOption("dark");assert.equal(await page.locator("html").getAttribute("data-theme"),"dark");await nav("对话");assert.equal(await page.locator("#messages article").count(),1);assert.deepEqual(errors,[]);assert.deepEqual(foreign,[]);
    await context.close();console.log("PIXH original browser smoke PASS",width,colorScheme);
  }
  // Browser-only synthetic IPC fixture: proves UI gating; not native or provider evidence.
  const context=await browser.newContext({viewport:{width:390,height:844}});
  await context.addInitScript(()=>{
    const snapshot={schema:1,revision:3,workspaces:[{id:"1",workspaceEpoch:"2",title:"Synthetic scope"}],selectedWorkspaceId:"1",runs:[{id:"2",workspaceId:"1",workspaceEpoch:"2",phase:"running",cancelRequested:false,resultState:"none"}],capabilities:{runtime:false,teams:false}};
    window.__smokeCalls=[];window.__smokeSnapshot=snapshot;
    window.__TAURI__={core:{invoke:async(command,payload)=>{window.__smokeCalls.push({command,payload});if(command==="get_snapshot")return structuredClone(snapshot);throw Error("synthetic unknown admission")}}};
  });
  const page=await context.newPage();await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
  await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
  let cancel=page.getByRole("button",{name:"请求取消",exact:true});assert.equal(await cancel.isDisabled(),true);
  assert.deepEqual(await page.evaluate(()=>window.__smokeCalls.map(c=>c.command)),["get_snapshot"]);
  await page.evaluate(()=>{window.__smokeSnapshot.capabilities.teams=true});await page.getByRole("button",{name:"刷新原生状态"}).click();await cancel.waitFor();assert.equal(await cancel.isEnabled(),true);
  await cancel.click();await page.getByText("取消结果未确认，不自动重试。",{exact:true}).waitFor();assert.equal(await cancel.isDisabled(),true);
  assert.deepEqual(await page.evaluate(()=>window.__smokeCalls),[{command:"get_snapshot",payload:{}},{command:"get_snapshot",payload:{}},{command:"request_cancel",payload:{workspaceId:"1",workspaceEpoch:"2",runId:"2",expectedRevision:3}}]);
  await context.close();console.log("PIXH original browser synthetic native gating PASS (not native execution)");
}finally{await browser?.close();await new Promise(ok=>server.close(ok))}
