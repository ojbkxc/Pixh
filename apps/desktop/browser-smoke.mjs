import {createServer} from "node:http";
import {readFile} from "node:fs/promises";
import {fileURLToPath} from "node:url";
import assert from "node:assert/strict";
const playwrightModule=process.env.PIXH_TEST_PLAYWRIGHT_MODULE||"playwright";
const {chromium}=await import(playwrightModule);
const asset=new Map([["/","index.html"],["/index.html","index.html"],["/styles.css","styles.css"],["/pixh.png","pixh.png"],["/app.mjs","app.mjs"],["/state.mjs","state.mjs"],["/bridge.mjs","bridge.mjs"],["/team-manual-lifecycle.mjs","team-manual-lifecycle.mjs"],["/markdown.mjs","markdown.mjs"]]);
const type={png:"image/png",html:"text/html; charset=utf-8",css:"text/css; charset=utf-8",mjs:"text/javascript; charset=utf-8"};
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
    await page.goto(origin);await page.locator("#chat").getByText("今天想从哪里开始？").waitFor();
    assert.equal(await page.locator("#connection").textContent(),"本地模式");
    assert.equal(await page.title(),"Pixh");
    assert.ok(await page.locator("#mode-strip").evaluate(strip => {
      const bounds = strip.getBoundingClientRect();
      return strip.scrollWidth <= strip.clientWidth && bounds.left >= 0 && bounds.right <= innerWidth;
    }), "all four modes fit without horizontal scrolling");
    assert.equal((await page.locator(".brand-name").textContent()).trim(), "Pixh");
    const marks = page.locator(".brand-mark, .emblem");
    assert.equal(await marks.count(), 3);
    assert.ok(await marks.evaluateAll(images => images.every(img =>
      img.complete && img.naturalWidth === 192 && img.naturalHeight === 192)));
    if(!mobile)assert.equal(await page.locator(".brand-name").isVisible(),true);
    const fits=async()=>{assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true,"horizontal overflow")};await fits();
    if(mobile){await page.locator("#open-nav").focus();await page.keyboard.press("Enter");assert.equal(await page.locator("#open-nav").getAttribute("aria-expanded"),"true");assert.equal(await page.locator(".brand-name").isVisible(),true);assert.equal(await page.evaluate(()=>document.getElementById("main").inert),true);await page.locator("#close-nav").focus();await page.keyboard.press("Shift+Tab");assert.equal(await page.locator("#sidebar").getByRole("button",{name:"设置",exact:true}).evaluate(e=>document.activeElement===e),true);await page.keyboard.press("Tab");assert.equal(await page.evaluate(()=>document.activeElement.id),"close-nav");await page.keyboard.press("Escape");assert.equal(await page.locator("#open-nav").getAttribute("aria-expanded"),"false");assert.equal(await page.evaluate(()=>document.activeElement.id),"open-nav");}
    if (!mobile) {
      await page.locator("#close-nav").click();
      assert.equal(await page.locator("#sidebar").isVisible(), false);
      assert.equal(await page.evaluate(() => document.activeElement.id), "open-nav");
    }
    await page.keyboard.press("Control+k");
    assert.equal(await page.evaluate(() => document.activeElement.id), "history-search");
    if (mobile) {
      await page.locator("#scrim").click({position:{x:width-5,y:100}});
      assert.equal(await page.locator("#sidebar").isVisible(), false);
    }
    await page.locator("#theme-toggle").click();
    assert.equal(await page.locator("html").getAttribute("data-appearance"), colorScheme === "dark" ? "light" : "dark");
    await page.locator("#theme-toggle").click();
    await nav("工作区对话");
    await page.locator("#back-to-notes").click();
    const prompt = page.locator("#prompt");
    await prompt.fill("保留这段草稿");
    await prompt.selectText();
    await page.locator('[data-insert="plan"]').click();
    assert.ok((await prompt.inputValue()).startsWith("保留这段草稿\n目标："));
    await page.locator("#insert-toggle").click();
    await page.keyboard.press("Escape");
    assert.equal(await page.locator("#insert-menu").isVisible(), false);
    await page.locator("#insert-toggle").click();
    await page.locator('[data-insert="todo"]').click();
    assert.ok((await prompt.inputValue()).includes("- [ ] "));
    assert.equal(await page.locator("#messages article").count(), 0);
    assert.equal(await page.evaluate(() => document.activeElement.id), "prompt");
    await fits();
    await page.locator("#prompt").fill("Actual local note <img src=x onerror=alert(1)>");
    await page.locator("#prompt").press("Control+Enter");
    await page.getByText("我的记录 · 未发送给模型").waitFor();assert.equal(await page.locator("#messages img").count(),0);
    await page.getByRole("button",{name:"复制消息",exact:true}).click();await fits();
    await page.reload();await page.getByText("我的记录 · 未发送给模型").waitFor();assert.equal(await page.title(),"Pixh");assert.equal(await page.locator("#messages article").count(),1);
    await nav("团队任务");await page.locator("#task-title").fill("Review prototype");await page.locator("#task-owner").fill("Local owner");await page.getByRole("button",{name:"创建任务"}).click();
    assert.equal(await page.locator("#task-progress").textContent(), "已完成 0 / 1");
    const status=page.getByRole("combobox",{name:"任务状态：Review prototype · Local owner"});await status.selectOption("doing");assert.equal(await status.inputValue(),"doing");assert.equal(await status.evaluate(e=>document.activeElement===e),true);await fits();
    await status.selectOption("done");
    assert.equal(await page.locator("#task-progress").textContent(), "已完成 1 / 1");
    await page.locator("#task-title").fill("Temporary task");await page.getByRole("button",{name:"创建任务"}).click();
    const delTemp=page.getByRole("button",{name:"删除任务：Temporary task · 未分配",exact:true});await delTemp.focus();await page.keyboard.press("Enter");
    assert.equal(await delTemp.count(),0);
    assert.equal(await page.getByRole("button",{name:"删除任务：Review prototype · Local owner",exact:true}).evaluate(e=>document.activeElement===e),true,"keyboard task delete restores focus to surviving task");
    await fits();
    await nav("设置");await page.locator("#theme").selectOption("dark");assert.equal(await page.locator("html").getAttribute("data-theme"),"dark");await nav("对话");assert.equal(await page.locator("#messages article").count(),1);
    await prompt.fill("第一条草稿");
    // Colleague's history search/delete must remain intact; retain original note.
    if(mobile)await page.locator("#open-nav").click();await page.locator("#new-chat").click();assert.equal(await prompt.inputValue(), "");
    await prompt.fill("Temporary second note");await page.locator("#prompt").press("Enter");
    await prompt.fill("第二条草稿");
    for (const [name, expected] of [[/打开对话 Actual local/, "第一条草稿"], [/打开对话 Temporary second/, "第二条草稿"]]) {
      if (mobile) await page.locator("#open-nav").click();
      await page.getByRole("button", {name}).click();
      assert.equal(await prompt.inputValue(), expected);
    }
    assert.ok(!await page.evaluate(() => JSON.stringify(localStorage).includes("条草稿")));
    if(mobile)await page.locator("#open-nav").click();const search=page.locator("#history-search");await search.fill("not found");await page.getByText("没有匹配的对话。",{exact:true}).waitFor();await search.press("Escape");assert.equal(await search.inputValue(),"");assert.equal(await page.locator(".history-row").count(),2);await search.fill("Temporary second");await page.getByRole("button",{name:/打开对话 Temporary second/}).waitFor();assert.equal(await page.locator(".history-row").count(),1);
    await page.getByRole("button",{name:/删除对话 Temporary second/}).focus();await page.keyboard.press("Enter");await page.getByText("没有匹配的对话。",{exact:true}).waitFor();assert.equal(await search.evaluate(e=>document.activeElement===e),true,"keyboard delete returns to search when filtered rows empty");await search.fill("Actual local");await page.getByRole("button",{name:/打开对话 Actual local/}).click();assert.equal(await page.locator("#messages article").count(),1);await page.getByText("我的记录 · 未发送给模型").waitFor();await fits();
    assert.equal(await prompt.inputValue(), "第一条草稿");
    // Same-titled records have distinct accessible names, then delete one
    // with keyboard and retain focus on the surviving history row.
    for(let i=0;i<2;i++){if(mobile)await page.locator("#open-nav").click();await page.locator("#new-chat").click();await page.locator("#prompt").fill("Same title");await page.locator("#prompt").press("Enter")}
    if(mobile)await page.locator("#open-nav").click();await search.fill("Same title");
    const first=page.getByRole("button",{name:"打开对话 Same title（同名对话 1/2）",exact:true});const second=page.getByRole("button",{name:"打开对话 Same title（同名对话 2/2）",exact:true});assert.equal(await first.count(),1);assert.equal(await second.count(),1);
    await page.getByRole("button",{name:"删除对话 Same title（同名对话 1/2）",exact:true}).focus();await page.keyboard.press("Enter");const surviving=page.getByRole("button",{name:"打开对话 Same title",exact:true});await surviving.waitFor();assert.equal(await surviving.evaluate(e=>document.activeElement===e),true);
    const rename = page.getByRole("button", {name: "重命名对话 Same title", exact: true});
    await rename.click();
    const title = page.getByRole("textbox", {name: "新标题"});
    await title.fill("  ");
    assert.ok(await page.getByRole("button", {name: "保存标题"}).isDisabled());
    await title.press("Escape");
    assert.ok(await rename.evaluate(el => document.activeElement === el));
    await rename.click();
    await title.fill("  整理笔记  ");
    await title.press("Enter");
    const renamed = page.getByRole("button", {name: "打开对话 整理笔记", exact: true});
    assert.ok(await renamed.evaluate(el => document.activeElement === el));
    await page.reload();
    if (mobile) await page.locator("#open-nav").click();
    await renamed.click();
    assert.ok((await page.locator("#messages article").textContent()).includes("Same title"));
    await nav("设置");
    const saveKey = page.locator("#note-save-key");
    await saveKey.selectOption("modifier");
    await fits();
    await page.reload();
    assert.equal(await saveKey.inputValue(), "modifier");
    await prompt.fill("多行草稿");
    await prompt.press("Enter");
    assert.equal(await prompt.inputValue(), "多行草稿\n");
    await prompt.press("Control+Enter");
    assert.equal(await prompt.inputValue(), "");
    assert.ok((await page.locator("#messages").textContent()).includes("多行草稿"));
    await fits();
    assert.deepEqual(errors,[]);assert.deepEqual(foreign,[]);
    await context.close();console.log("PIXH original browser smoke PASS",width,colorScheme);
  }
  // Pin and unpin an inactive conversation without changing the active draft.
  {
    const page = await browser.newPage({viewport:{width:320, height:640}});
    await page.goto(origin);
    const prompt = page.locator("#prompt");
    await prompt.fill("第一条");
    await prompt.press("Enter");
    await page.keyboard.press("Control+Shift+o");
    await prompt.fill("第二条");
    await prompt.press("Enter");
    await prompt.fill("待补充");
    await page.locator("#open-nav").click();
    const pin = page.getByRole("button", {name:"置顶对话 第一条", exact:true});
    const titles = () => page.locator(".history-select").allTextContents();
    await pin.click();
    assert.ok(await pin.evaluate(el => el === document.activeElement));
    assert.deepEqual(await titles(), ["第一条", "第二条"]);
    assert.equal(await prompt.inputValue(), "待补充");
    assert.equal(await page.locator(".history-select[aria-current]").textContent(), "第二条");
    await page.reload();
    await page.locator("#open-nav").click();
    assert.equal(await pin.getAttribute("aria-pressed"), "true");
    assert.deepEqual(await titles(), ["第一条", "第二条"]);
    await pin.press("Enter");
    assert.deepEqual(await titles(), ["第二条", "第一条"]);
    assert.ok(await page.locator("#history").evaluate(el => el.scrollWidth <= el.clientWidth));
    const activeMessage = await page.locator("#messages article").elementHandle();
    const search = page.locator("#history-search");
    await search.fill("条");
    await search.press("ArrowDown");
    await page.keyboard.press("ArrowDown");
    assert.equal(await page.evaluate(() => document.activeElement.textContent), "第一条");
    await page.keyboard.press("ArrowDown");
    assert.equal(await page.evaluate(() => document.activeElement.id), "history-search");
    await search.fill("第一");
    assert.ok(await activeMessage.evaluate(el => el.isConnected));
    await search.press("Enter");
    assert.equal(await page.locator("#messages article").evaluate(el => el.firstChild.data), "第一条");
    assert.ok(await page.locator("#sidebar").isHidden());
    await page.close();
    console.log("PIXH persistent conversation pins and keyboard search PASS");
  }
  // Branch a local note on a narrow screen. A rejected write must leave the
  // draft and history intact, and a committed branch must survive a reload.
  {
    const page = await browser.newPage({viewport: {width: 320, height: 680}});
    await page.goto(origin);
    const prompt = page.locator("#prompt");
    const texts = () => page.locator("#messages article").evaluateAll(items =>
      items.map(item => item.firstChild.textContent));
    for (const text of ["原记录", "分支起点", "仅原对话"]) {
      await prompt.fill(text);
      await prompt.press("Enter");
    }
    const draft = "留在原对话的草稿\n".repeat(8);
    await prompt.fill(draft);
    await prompt.evaluate(el => el.setSelectionRange(2, 4));
    const height = await prompt.evaluate(el => el.offsetHeight);
    const fork = page.getByRole("button", {name: "从第 2 条消息创建分支"});
    await page.evaluate(() => {
      const original = Storage.prototype.setItem;
      Storage.prototype.setItem = function () {
        Storage.prototype.setItem = original;
        throw new DOMException("fixture", "QuotaExceededError");
      };
    });
    await fork.click();
    assert.equal(await page.locator(".history-row").count(), 1);
    assert.equal(await prompt.inputValue(), draft);
    await fork.press("Enter");
    assert.equal(await prompt.inputValue(), "");
    assert.deepEqual(await texts(), ["原记录", "分支起点"]);
    await prompt.fill("仅分支");
    await prompt.press("Enter");
    await page.locator("#open-nav").click();
    await page.locator('[data-view="settings"]').click();
    await page.locator("#open-nav").click();
    await page.getByRole("button", {name:"打开对话 原记录", exact:true}).click();
    assert.deepEqual(await prompt.evaluate(el => [el.offsetHeight, el.selectionStart, el.selectionEnd]), [height, 2, 4]);
    assert.equal(await prompt.inputValue(), draft);
    assert.deepEqual(await texts(), ["原记录", "分支起点", "仅原对话"]);
    await page.locator("#open-nav").click();
    await page.getByRole("button", {name:"打开对话 分支 · 原记录", exact:true}).click();
    await page.reload();
    assert.deepEqual(await texts(), ["原记录", "分支起点", "仅分支"]);
    await page.close();
  }
  // Message-level find is scoped to the current panel. Searching a synthetic
  // transcript must not fetch more data, rewrite the transcript or save queries.
  {
    const page = await browser.newPage({viewport:{width:320, height:640}});
    await page.addInitScript(() => {
      window.findCalls = [];
      window.pixhHost = {invoke: async command => {
        window.findCalls.push(command);
        if (command === "get_snapshot") return {
          schema:1, revision:5, workspaces:[{id:"1", workspaceEpoch:"2", title:"测试"}],
          selectedWorkspaceId:"1", runs:[], capabilities:{runtime:false, teams:true, transcript:true},
        };
        if (command === "read_transcript") return {
          workspaceId:"1", workspaceEpoch:"2", revision:5, nextAfterRevision:null,
          entries:[
            {id:"2", revision:2, role:"user", replyTo:null, text:"测试提问"},
            {id:"3", revision:4, role:"assistant", replyTo:"2", text:"原生内容"},
          ],
        };
        throw Error("unexpected command");
      }};
    });
    await page.goto(origin);
    const prompt = page.locator("#prompt"), query = page.locator("#find-query");
    const count = () => page.locator("#find-count").textContent();
    for (const text of ["[Pixh] [Pixh]", "内容\n".repeat(80), "结束 [pixh]"]) {
      await prompt.fill(text);
      await prompt.press("Enter");
    }
    await prompt.fill("保留草稿");
    await prompt.press("Control+f");
    await query.fill("[PIXH]");
    assert.equal(await count(), "1 / 2");
    const scroll = () => page.locator("#messages").evaluate(el => el.scrollTop);
    const start = await scroll();
    await query.press("Enter");
    assert.equal(await count(), "2 / 2");
    assert.ok(await scroll() > start);
    await query.press("Shift+Enter");
    assert.equal(await count(), "1 / 2");
    await page.locator("#find-prev").click();
    assert.equal(await count(), "2 / 2");
    assert.ok(await page.locator("#message-find").evaluate(el => el.scrollWidth <= el.clientWidth));
    await query.fill("未发送给模型");
    assert.equal(await count(), "0 / 0");
    await query.press("Escape");
    assert.ok(await query.isHidden());
    assert.equal(await prompt.inputValue(), "保留草稿");
    assert.ok(await prompt.evaluate(el => el === document.activeElement));
    await page.locator("#find-toggle").click();
    await query.fill("内容");
    await page.locator("#open-nav").click();
    await page.locator('[data-view="native-chat"]').click();
    assert.ok(await query.isHidden());
    await page.locator("#transcript-refresh").click();
    const transcript = page.locator("#transcript-entries");
    await transcript.locator(".assistant-entry").waitFor();
    const snapshot = () => page.evaluate(() => [window.findCalls, JSON.stringify(localStorage),
      document.getElementById("transcript-entries").innerHTML]);
    const before = await snapshot();
    await page.locator("#find-toggle").click();
    assert.equal(await query.inputValue(), "");
    await query.fill("[PIXH]");
    assert.equal(await count(), "0 / 0");
    await query.fill("原生内容");
    assert.equal(await count(), "1 / 1");
    await page.locator("#find-close").click();
    assert.deepEqual(await snapshot(), before);
    await page.close();
    console.log("PIXH local and synthetic transcript find PASS");
  }
  // Exercise only explicit file choices, under the desktop content policy.
  // The sample markup must never become a script, an image or an outbound link.
  {
    const page = await browser.newPage({viewport:{width:320, height:620}, colorScheme:"dark"});
    const config = JSON.parse(await readFile(new URL("./src-tauri/tauri.conf.json", import.meta.url)));
    // Test CSP containment without allowing a regression to reach a foreign host.
    await page.route("**/*",route=>new URL(route.request().url()).origin===origin?route.continue():route.abort());
    await page.route(origin + "/", async route => {
      const response = await route.fetch();
      await route.fulfill({response, headers:{...response.headers(), "Content-Security-Policy":config.app.security.csp}});
    });
    await page.goto(origin, {waitUntil:"networkidle"});
    const requests = [], errors = [];
    page.on("request", r => { if (!r.url().startsWith("data:")) requests.push(r.url()); });
    page.on("pageerror", e => errors.push(e.message));
    const prompt = page.locator("#prompt"), dialog = page.locator("#file-preview");
    const content = page.locator("#preview-body");
    await prompt.fill("不要改动这段草稿");
    const saved = await page.evaluate(() => JSON.stringify(localStorage));
    async function choose(name, data, mimeType = "text/plain") {
      await page.locator("#insert-toggle").click();
      const request = page.waitForEvent("filechooser");
      await page.locator("#preview-open").click();
      await (await request).setFiles({name, mimeType, buffer:Buffer.from(data)});
      await dialog.waitFor();
      await content.waitFor();
      assert.ok(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth));
      assert.equal(await page.locator("#preview-name").textContent(), name);
    }
    async function close() {
      await page.locator("#preview-close").click();
      await dialog.waitFor({state:"hidden"});
      await page.waitForFunction(() => !document.getElementById("preview-body").childElementCount);
    }
    const markup = '<img src="https://invalid.example/pixel" onerror="alert(1)">';
    const markdown = "# 笔记\n- 只在本机\n" + markup + "\n![x](https://invalid.example/img)\n~~~html\n" + markup + "\n~~~";
    await choose("笔记.md", markdown);
    assert.equal(await content.locator("h1").textContent(), "笔记");
    assert.equal(await content.locator("li").textContent(), "只在本机");
    assert.equal(await content.locator("pre").textContent(), markup);
    assert.equal(await content.locator("img, a, script, iframe").count(), 0);
    await page.locator("#preview-source").click();
    assert.equal(await content.textContent(), markdown);
    await page.keyboard.press("Escape");
    await page.locator("#insert-toggle").waitFor();
    await page.waitForFunction(() => document.activeElement.id === "insert-toggle");
    await choose("source.html", markup, "text/html");
    assert.equal(await content.locator("pre").textContent(), markup);
    assert.equal(await content.locator("img").count(), 0);
    await close();
    await choose("fix.patch", "@@ -1 +1 @@\n-old\n+new");
    assert.equal(await content.locator(".add").textContent(), "+new\n");
    assert.equal(await content.locator(".remove").textContent(), "-old\n");
    await close();
    await page.setViewportSize({width:1024, height:768});
    await choose("picture.png", await readFile(new URL("./pixh.png", import.meta.url)), "image/png");
    await content.locator("img").evaluate(image => image.decode());
    assert.ok((await content.locator("img").getAttribute("src")).startsWith("data:image/png;"));
    await close();
    // A short silent PCM WAV with controls only, never autoplay.
    const wave = Buffer.from("524946466400000057415645666d74201000000001000100401f0000401f0000010008006461746140000000", "hex");
    await choose("sample.wav", Buffer.concat([wave, Buffer.alloc(64, 128)]), "audio/wav");
    await page.waitForFunction(() => document.querySelector("#preview-body audio")?.readyState >= 1);
    assert.ok(await content.locator("audio").evaluate(a => a.controls && a.paused));
    await close();
    await choose("bytes.bin", [0, 255, 42]);
    assert.equal(await content.locator("pre").textContent(), "00 ff 2a");
    const append = page.locator("#preview-append");
    assert.ok(await append.isHidden());
    await close();
    await choose("large.txt", "X".repeat(20000));
    assert.ok(await append.isDisabled());
    await close();
    await choose("partial.txt", "X".repeat(1024 * 1024 + 1));
    assert.ok(await append.isHidden());
    await close();
    assert.equal(await prompt.inputValue(), "不要改动这段草稿");
    assert.equal(await page.locator("#messages article").count(), 0);
    assert.equal(await page.evaluate(() => JSON.stringify(localStorage)), saved);
    assert.equal(await page.locator("#preview-picker").inputValue(), "");
    await choose("pi.jsonl", [
      {type:"session",version:3,id:"demo",cwd:"hidden-path"},
      {type:"message",id:"one",parentId:null,message:{role:"user",content:"shared"}},
      {type:"message",id:"two",parentId:"one",message:{role:"assistant",content:markup}},
      {type:"branch_summary",id:"three",parentId:"one",summary:"other branch"},
    ].map(x=>JSON.stringify(x)).join("\n"));
    const branch = page.getByLabel("pi 会话分支");
    assert.ok((await content.textContent()).includes("other branch"));
    await branch.selectOption("0");
    assert.equal(await content.locator("pre").last().textContent(), markup);
    assert.equal(await content.locator("img,script").count(),0);
    assert.ok(await append.isHidden());
    assert.equal(await prompt.inputValue(), "不要改动这段草稿");
    await close();
    await choose("stale.txt", "绝不追加");
    await prompt.evaluate(el => {el.value = "新草稿"});
    await append.click();
    assert.ok(await append.isDisabled());
    assert.equal(await prompt.inputValue(), "新草稿");
    await close();
    await choose("source.md", markdown);
    await append.click();
    await page.waitForFunction(() => document.activeElement.id === "prompt");
    assert.equal(await prompt.inputValue(), "新草稿\n" + markdown);
    assert.equal(await page.locator("#messages article").count(), 0);
    assert.equal(await page.evaluate(() => JSON.stringify(localStorage)), saved);
    assert.deepEqual(requests, []);
    assert.deepEqual(errors, []);
    await page.close();
    console.log("PIXH read-only local file preview PASS");
  }
  // Exercise a long, unbroken note at the minimum supported desktop size.
  {
    const page = await browser.newPage({viewport: {width: 320, height: 480}});
    await page.goto(origin);
    const fits = () => page.locator("#chat").evaluate(el =>
      el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight);
    assert.ok(await fits());
    await page.locator("#prompt").fill("长消息".repeat(1000));
    await page.locator("#prompt").press("Enter");
    await page.locator("#messages article").waitFor();
    assert.ok(await fits());
    assert.ok(await page.locator("#messages").evaluate(el =>
      el.scrollWidth <= el.clientWidth && el.scrollHeight > el.clientHeight));
    await page.setViewportSize({width: 1024, height: 680});
    await page.locator("#sidebar").waitFor();
    await page.keyboard.press("Control+Shift+o");
    assert.equal(await page.locator("#messages article").count(), 0);
    await page.close();
  }
  // Check text scaling and touch targets separately from the default desktop layout.
  {
    const page = await browser.newPage({viewport: {width: 320, height: 480}, hasTouch: true});
    await page.goto(origin);
    for (const width of [320, 360, 393, 412]) {
      await page.setViewportSize({width, height: 720});
      for (const scale of [1, 1.3, 1.5]) {
        const problems = await page.evaluate(scale => {
          document.documentElement.style.fontSize = scale * 100 + "%";
          const nodes = document.querySelectorAll("header, #mode-strip, .mode-tab, #chat, #composer, #prompt, .starters, #chat button");
          return [...nodes].filter(el => el.getClientRects().length).filter(el => el.scrollWidth > el.clientWidth + 1 ||
            (el.matches("button") && (el.offsetHeight < 48 || el.offsetWidth < 48)))
            .map(el => el.id || el.className);
        }, scale);
        assert.deepEqual(problems, [], "layout at " + width + " and " + scale);
      }
    }
    await page.close();
  }
  // A quotation only edits its own composer. No additional read or write is
  // made to the synthetic native bridge, even on an oversized draft.
  {
    const page = await browser.newPage({viewport: {width: 1024, height: 768}});
    await page.addInitScript(() => {
      window.calls = [];
      window.pixhHost = {invoke: async command => {
        window.calls.push(command);
        if (command === "get_snapshot") return {
          schema: 1, revision: 5, workspaces: [{id:"1", workspaceEpoch:"7", title:"测试"}],
          selectedWorkspaceId:"1", runs:[], capabilities:{runtime:false, teams:true, transcript:true},
        };
        if (command === "read_transcript") return {
          workspaceId:"1", workspaceEpoch:"7", revision:5, nextAfterRevision:null,
          entries:[
            {id:"3", revision:2, role:"user", replyTo:null, text:"提问"},
            {id:"4", revision:4, role:"assistant", replyTo:"3", text:"原生回复\n第二行"},
          ],
        };
        throw Error("unexpected command");
      }};
    });
    await page.goto(origin);
    const prompt = page.locator("#prompt");
    await prompt.fill("开头片段结尾");
    await prompt.press("Enter");
    await prompt.fill("左右");
    await prompt.evaluate(el => { el.setSelectionRange(0, 1); el.blur(); });
    await page.locator("#messages article").evaluate(el =>
      getSelection().setBaseAndExtent(el.firstChild, 2, el.firstChild, 4));
    const quote = page.locator("#messages .quote-btn");
    await quote.click();
    assert.equal(await prompt.inputValue(), "左\n\n> 片段\n\n右");
    assert.equal(await prompt.evaluate(el => el.selectionStart), (await prompt.inputValue()).length - 1);
    const full = "x".repeat(20000);
    await prompt.fill(full);
    await quote.click();
    assert.equal(await prompt.inputValue(), full);
    assert.equal(await page.locator("#messages article").count(), 1);
    await page.locator('[data-view="native-chat"]').click();
    await page.locator("#transcript-refresh").click();
    const native = page.locator("#transcript-input");
    const nativeQuote = page.locator(".assistant-entry .quote-btn");
    await nativeQuote.waitFor();
    const calls = await page.evaluate(() => window.calls);
    await nativeQuote.click();
    assert.equal(await native.inputValue(), "> 原生回复\n> 第二行\n\n");
    assert.equal(await native.evaluate(el => el === document.activeElement), true);
    assert.ok(!await page.evaluate(() => JSON.stringify(localStorage).includes("原生回复")));
    const long = "🦀".repeat(499);
    await native.fill(long);
    await nativeQuote.click();
    assert.equal(await native.inputValue(), long);
    assert.equal(await prompt.inputValue(), full);
    assert.deepEqual(await page.evaluate(() => window.calls), calls);
    await page.close();
    console.log("PIXH quote and draft isolation PASS");
  }
  // Browser-only synthetic IPC fixture: proves UI gating; not native or provider evidence.
  const context=await browser.newContext({viewport:{width:390,height:844}});
  await context.addInitScript(()=>{
    const snapshot={schema:1,revision:3,workspaces:[{id:"1",workspaceEpoch:"2",title:"Synthetic scope"}],selectedWorkspaceId:"1",runs:[{id:"2",workspaceId:"1",workspaceEpoch:"2",phase:"queued",cancelRequested:false,resultState:"none"}],capabilities:{runtime:false,teams:false}};
    window.__smokeCalls=[];window.__smokeSnapshot=snapshot;
    window.__TAURI__={core:{invoke:async(command,payload)=>{window.__smokeCalls.push({command,payload});if(command==="get_snapshot")return structuredClone(snapshot);if(command==="queue_run"){snapshot.revision++;snapshot.runs.push({id:"3",workspaceId:"1",workspaceEpoch:"2",phase:"queued",cancelRequested:false,resultState:"none"});return}throw Error("synthetic unknown admission")}}};
  });
  const page=await context.newPage();await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
  await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
  const cancel=page.getByRole("button",{name:"请求取消 · 运行 #2",exact:true}),queue=page.getByRole("button",{name:"加入原生任务队列",exact:true});assert.equal(await cancel.isDisabled(),true);assert.equal(await queue.isDisabled(),true);
  assert.deepEqual(await page.evaluate(()=>window.__smokeCalls.map(c=>c.command)),["get_snapshot"]);
  await page.evaluate(()=>{window.__smokeSnapshot.capabilities.teams=true});await page.getByRole("button",{name:"刷新原生状态"}).click();await cancel.waitFor();assert.equal(await cancel.isEnabled(),true);assert.equal(await queue.isEnabled(),true);
  await queue.focus();await page.keyboard.press("Enter");await page.getByText("运行 #3 · 排队中 · 无结果",{exact:true}).waitFor();assert.equal(await queue.evaluate(e=>document.activeElement===e),true);
  await cancel.click();await page.getByText("取消结果未确认，不自动重试。",{exact:true}).waitFor();assert.equal(await cancel.isDisabled(),true);assert.equal(await queue.isDisabled(),true);
  assert.deepEqual(await page.evaluate(()=>window.__smokeCalls),[{command:"get_snapshot",payload:{}},{command:"get_snapshot",payload:{}},{command:"queue_run",payload:{workspaceId:"1",workspaceEpoch:"2",expectedRevision:3}},{command:"get_snapshot",payload:{}},{command:"request_cancel",payload:{workspaceId:"1",workspaceEpoch:"2",runId:"2",expectedRevision:4}}]);
  // Explicit readback resolves an uncertain admitted cancellation without replay.
  await page.evaluate(()=>{window.__smokeSnapshot.revision=5;const run=window.__smokeSnapshot.runs.find(r=>r.id==="2");run.phase="closed";run.cancelRequested=true});
  await page.getByRole("button",{name:"刷新原生状态"}).click();
  await page.getByText("运行 #2 · 已关闭 · 无结果",{exact:true}).waitFor();
  assert.equal(await page.getByRole("button",{name:"已请求取消 · 运行 #2",exact:true}).isDisabled(),true);
  assert.equal(await page.evaluate(()=>window.__smokeCalls.filter(c=>c.command==="request_cancel").length),1);
  await context.close();console.log("PIXH original browser synthetic native gating PASS (not native execution)");
  // Explicit independent workspace capability and scoped CAS. Synthetic host only.
  for(const width of [1280,390]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:3,workspaces:[{id:"1",workspaceEpoch:"2",title:"Research"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:true}};
      window.__workspaceSmoke={s,calls:[],fail:false};
      window.pixhHost={invoke:async(command,payload)=>{
        window.__workspaceSmoke.calls.push({command,payload});
        if(command==="get_snapshot")return structuredClone(s);
        if(command==="create_workspace"){if(window.__workspaceSmoke.fail)throw Error("uncertain synthetic create");s.workspaces.push({id:"2",workspaceEpoch:"7",title:payload.title});s.revision++;return}
        if(command==="select_workspace"){s.selectedWorkspaceId=payload.workspaceId;s.revision++;return}
        if(command==="queue_run"){s.runs.push({id:"3",workspaceId:payload.workspaceId,workspaceEpoch:payload.workspaceEpoch,phase:"queued",cancelRequested:false,resultState:"none"});s.revision++;return}
        throw Error("unexpected command");
      }};
    });
    const page=await context.newPage();await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    await page.getByText("服务未提供原生工作区管理能力。",{exact:true}).waitFor();assert.equal(await page.getByRole("button",{name:"创建原生工作区",exact:true}).count(),0);
    await page.evaluate(()=>{window.__workspaceSmoke.s.capabilities.workspaces=true});await page.getByRole("button",{name:"刷新原生状态"}).click();
    const input=page.getByRole("textbox",{name:"新工作区名称"});await input.fill("Research");await input.press("Enter");await page.getByRole("option",{name:"Research · #2",exact:true}).waitFor({state:"attached"});
    assert.equal(await input.inputValue(),"");assert.equal(await page.locator("#native-workspace-choice").inputValue(),"1");assert.equal(await page.getByRole("button",{name:"切换原生工作区",exact:true}).isDisabled(),true);
    await page.locator("#native-workspace-choice").selectOption("2");await page.getByRole("button",{name:"切换原生工作区",exact:true}).click();await page.getByText("当前工作区：Research · #2",{exact:true}).waitFor();assert.equal(await page.getByRole("button",{name:"切换原生工作区",exact:true}).isDisabled(),true);
    await page.getByRole("button",{name:"加入原生任务队列",exact:true}).click();await page.getByText("运行 #3 · 排队中 · 无结果",{exact:true}).waitFor();
    await page.evaluate(()=>{window.__workspaceSmoke.fail=true});await input.fill("Do not lose draft");await page.getByRole("button",{name:"创建原生工作区",exact:true}).click();await page.getByText("创建工作区结果未确认，不自动重试。",{exact:true}).waitFor();
    assert.equal(await input.inputValue(),"Do not lose draft");assert.equal(await input.isDisabled(),true);
    const mutations=await page.evaluate(()=>window.__workspaceSmoke.calls.filter(c=>c.command!=="get_snapshot"));
    assert.deepEqual(mutations,[{command:"create_workspace",payload:{title:"Research",expectedRevision:3}},{command:"select_workspace",payload:{workspaceId:"2",workspaceEpoch:"7",expectedRevision:4}},{command:"queue_run",payload:{workspaceId:"2",workspaceEpoch:"7",expectedRevision:5}},{command:"create_workspace",payload:{title:"Do not lose draft",expectedRevision:6}}]);
    await page.getByRole("button",{name:"刷新原生状态"}).click();assert.equal(await input.inputValue(),"Do not lose draft");
    assert.equal(await page.evaluate(()=>window.__workspaceSmoke.calls.filter(c=>c.command==="create_workspace").length),2);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await context.close();console.log("PIXH synthetic native workspace CAS PASS",width);
  }
  // Explicit team catalog synthetic wire; no API, SQLite, or native execution claim.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800},colorScheme:width===390?"dark":"light"});
    await context.addInitScript(()=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"1",title:"Team"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false}},catalog={workspaceId:"1",workspaceEpoch:"1",revision:2,members:[],tasks:[]};
      const mock={s,catalog,calls:[],fail:false};window.__teamMock=mock;
      const derive=()=>{for(const t of catalog.tasks){t.blockedBy=t.dependencies.filter(id=>catalog.tasks.find(t=>t.id===id).manualCompletedRevision===null);t.status=t.blockedBy.length?"dependency-blocked":t.assignee===null?"unassigned":t.kind==="human-manual"?"ready-manual":"execution-prerequisites-met"}};
      window.pixhHost={invoke:async(c,p)=>{
        mock.calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_team_catalog_capabilities")return {schema:1,workspaceId:"1",workspaceEpoch:"1",revision:s.revision,capabilities:{teamCatalog:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){if(p.expectedRevision!==s.revision||p.workspaceId!=="1"||p.workspaceEpoch!=="1")throw Error();return structuredClone(catalog)}
        if(c!=="edit_team_catalog"||p.scope.expectedRevision!==s.revision||p.scope.workspaceEpoch!=="1"||p.scope.workspaceId!=="1")throw Error();
        const e=p.edit,rev=++s.revision;catalog.revision=rev;
        if(e.type==="create-member")catalog.members.push({id:String(rev),kind:e.kind,name:e.name,roleLabel:e.roleLabel,configRevision:rev});
        else if(e.type==="create-task")catalog.tasks.push({id:String(rev),kind:e.kind,title:e.title,description:e.description,assignee:null,assignmentRevision:rev,dependencies:e.dependencies,dependencyRevision:rev,modifiedRevision:rev,manualCompletedRevision:null});
        else if(e.type==="edit-member"){const m=catalog.members.find(m=>m.id===e.memberId);if(m.configRevision!==e.expectedConfigRevision)throw Error();Object.assign(m,{name:e.name,roleLabel:e.roleLabel,configRevision:rev})}
        else {const t=catalog.tasks.find(t=>t.id===e.taskId);if(e.type==="assign"){if(e.expectedAssignmentRevision!==t.assignmentRevision)throw Error();Object.assign(t,{assignee:e.memberId,assignmentRevision:rev,modifiedRevision:rev})}
          else if(e.type==="set-dependencies"){if(e.expectedDependencyRevision!==t.dependencyRevision)throw Error();Object.assign(t,{dependencies:e.dependencies,dependencyRevision:rev,modifiedRevision:rev})}
          else if(e.type==="edit-task"){if(e.expectedTaskRevision!==t.modifiedRevision)throw Error();Object.assign(t,{title:e.title,description:e.description,modifiedRevision:rev})}else throw Error()}
        derive();if(mock.fail)throw Error("committed but unconfirmed");
        return {requestId:String(rev+100),disposition:"committed",snapshot:structuredClone(catalog)};
      }};
    });
    const page=await context.newPage(),errs=[];page.on("pageerror",()=>errs.push("page-error"));await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    assert.equal(await page.locator("#team-catalog").isVisible(),false);assert.deepEqual(await page.evaluate(()=>window.__teamMock.calls.map(x=>x.c)),["get_snapshot"]);
    await page.evaluate(()=>window.__teamMock.s.capabilities.teamCatalog=true);await page.getByRole("button",{name:"刷新原生状态"}).click();await page.locator("#catalog-refresh").click();
    const waitRev=async rev=>page.waitForFunction(value=>document.getElementById("catalog-status").textContent===value,"原生目录已核验 · 版本 "+rev);
    await waitRev(2);await page.locator("#catalog-create-member").focus();await page.keyboard.press("Enter");assert.equal(await page.getByLabel("成员类型").evaluate(e=>document.activeElement===e),true);await page.getByLabel("成员类型").selectOption("agent-seat");await page.getByLabel("成员名称").fill("Dev <img>");await page.getByLabel("角色说明").fill("计划研发");await page.locator("#catalog-save").focus();await page.keyboard.press("Enter");await waitRev(3);
    assert.equal(await page.locator("#catalog-refresh").evaluate(e=>document.activeElement===e),true);assert.equal(await page.locator("#team-catalog img").count(),0);
    await page.locator("#catalog-member-edit-3").click();await page.getByLabel("角色说明").fill("研发计划");await page.locator("#catalog-save").click();await waitRev(4);
    await page.locator("#catalog-create-task").click();await page.getByLabel("任务类型").selectOption("planned-execution");await page.getByLabel("任务标题").fill("Build");await page.getByLabel("任务描述（最多 1000 UTF-8 字节）").fill("Actual catalog");await page.locator("#catalog-save").click();await waitRev(5);
    await page.locator("#catalog-assign-5").click();await page.getByLabel("负责人",{exact:true}).selectOption("3");await page.locator("#catalog-save").click();await waitRev(6);
    await page.getByText("计划执行任务 · 执行条件已满足（未启动）",{exact:true}).waitFor();
    await page.locator("#catalog-create-task").click();await page.getByLabel("任务标题").fill("Review manually");await page.getByRole("checkbox",{name:"Build · #5",exact:true}).check();await page.locator("#catalog-save").click();await waitRev(7);
    await page.getByText("人工任务 · 等待依赖",{exact:true}).waitFor();
    await page.locator("#catalog-set-dependencies-5").click();await page.getByRole("checkbox",{name:"Review manually · #7",exact:true}).check();assert.equal(await page.locator("#catalog-save").isDisabled(),true);await page.locator("#catalog-cancel").click();
    await page.locator("#catalog-set-dependencies-7").click();await page.getByRole("checkbox",{name:"Build · #5",exact:true}).uncheck();await page.locator("#catalog-save").click();await waitRev(8);
    await page.locator("#catalog-edit-task-7").click();await page.getByLabel("任务标题").fill("Unknown outcome");await page.evaluate(()=>window.__teamMock.fail=true);await page.locator("#catalog-save").click();await page.getByText("保存团队目录结果未确认，不自动重试。",{exact:true}).waitFor();
    assert.equal(await page.getByLabel("任务标题").inputValue(),"Unknown outcome");assert.equal(await page.locator("#catalog-save").isDisabled(),true);
    await page.locator("#catalog-refresh").click();await page.locator("#catalog-reconcile").waitFor();await page.locator("#catalog-reconcile").click();await waitRev(9);
    const writes=await page.evaluate(()=>window.__teamMock.calls.filter(x=>x.c==="edit_team_catalog"));
    assert.deepEqual(writes.map(x=>[x.p.scope.expectedRevision,x.p.edit.type]),[[2,"create-member"],[3,"edit-member"],[4,"create-task"],[5,"assign"],[6,"create-task"],[7,"set-dependencies"],[8,"edit-task"]]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.equal(await page.evaluate(()=>window.__teamMock.s.runs.length),0);await context.close();
    console.log("PIXH synthetic native team catalog PASS (not native execution)",width);
  }
  // Native setup should be discoverable before retained run history without
  // scrolling or implicitly invoking any native setup operation.
  for(const [width,height] of [[900,520],[390,700],[320,480]]){
    const context=await browser.newContext({viewport:{width,height}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Synthetic team"}],selectedWorkspaceId:"1",runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"closed",cancelRequested:false,resultState:"none"}],capabilities:{runtime:false,teams:true,transcript:true,workspaces:true,modelSetup:true,modelDisconnect:true,teamSetup:true}};
      const calls=[];window.__entryTeam={s,calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:s.capabilities.teamCatalog===true,sessionUncertain:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="get_team_catalog_setup")return {revision:s.revision,bodyStorage:s.capabilities.teamCatalog===true,teamStorage:s.capabilities.teamCatalog===true,teamEnabled:s.capabilities.teamCatalog===true,runtimeEnabled:false};
        if(c==="enable_team_catalog"&&p.expectedRevision===s.revision&&Object.keys(p).length===1&&!s.capabilities.teamCatalog){s.capabilities.teamCatalog=true;s.capabilities.teamManualLifecycle=true;return {status:"enabled",revision:s.revision,bodyStorage:true,teamStorage:true,teamEnabled:true}}
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:s.revision,entries:[],nextAfterRevision:null};
        throw Error("unexpected fixture command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));
    await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    const rect=await page.locator("#team-setup-refresh").boundingBox();
    assert.ok(rect&&rect.y>=0&&rect.y+rect.height<=height,"initial team setup read action in viewport");
    assert.equal(await page.locator("#team-setup").evaluate(e=>e.nextElementSibling.id),"runs-heading");
    assert.equal(await page.locator("#native-teams .task").count(),1);
    assert.equal(await page.locator("#team-setup-enable").isVisible(),false);
    assert.deepEqual(await page.evaluate(()=>window.__entryTeam.calls.filter(x=>["get_team_catalog_setup","enable_team_catalog"].includes(x.c))),[]);
    await page.locator("#team-setup-refresh").focus();await page.keyboard.press("Enter");await page.locator("#team-setup-enable").waitFor();
    await page.locator("#team-setup-enable").focus();await page.keyboard.press("Enter");
    await page.getByText("原生团队目录已启用。请读取所选工作区目录。",{exact:true}).waitFor();
    assert.equal(await page.locator("#native-teams").evaluate(e=>e.nextElementSibling.id),"team-setup");
    assert.equal(await page.locator("#native-teams .task").count(),1);
    assert.equal(await page.locator("#team-setup-enable").isVisible(),false);
    assert.deepEqual(await page.evaluate(()=>window.__entryTeam.calls.filter(x=>x.c==="enable_team_catalog")),[{c:"enable_team_catalog",p:{expectedRevision:8}}]);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);
    await context.close();console.log("PIXH native team setup discoverability PASS (synthetic)",width,height);
  }
  // Ordinary team opt-in fixture: real renderer and keyboard, synthetic IPC
  // only. No native migration/dialog, provider request or worker execution.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800},colorScheme:width===390?"dark":"light"});
    await context.addInitScript(()=>{
      const s={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team product"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:false,teams:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true}};
      const member={id:"3",kind:"human",name:"Reviewer",roleLabel:"Manual",configRevision:3};
      const t={id:"4",kind:"human-manual",title:"Review",description:"",assignee:"3",assignmentRevision:5,dependencies:[],dependencyRevision:4,modifiedRevision:5,manualCompletedRevision:null,status:"ready-manual",blockedBy:[]};
      const planned={...t,id:"5",kind:"planned-execution",title:"Plan only",assignee:null,status:"dependency-blocked",dependencies:["4"],blockedBy:["4"]};
      const catalog={workspaceId:"1",workspaceEpoch:"7",revision:5,members:[member],tasks:[t,planned]};
      const calls=[];window.__teamProduct={calls,s};
      const setup=()=>({revision:s.revision,bodyStorage:s.capabilities.teamCatalog===true,teamStorage:s.capabilities.teamCatalog===true,
        teamEnabled:s.capabilities.teamCatalog===true,runtimeEnabled:false});
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:s.capabilities.teamCatalog===true,sessionUncertain:false,
          catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:s.revision,entries:[],nextAfterRevision:null};
        if(c==="get_team_catalog_setup")return setup();
        if(c==="enable_team_catalog"){
          if(s.capabilities.teamCatalog||p.expectedRevision!==5||Object.keys(p).length!==1)throw Error("bad synthetic enable");
          s.capabilities.teamCatalog=true;s.capabilities.teamManualLifecycle=true;
          const {runtimeEnabled,...receipt}=setup();return {status:"enabled",...receipt};
        }
        if(!s.capabilities.teamCatalog)throw Error("team capability disabled");
        if(c==="get_team_catalog_capabilities")return {schema:1,workspaceId:"1",workspaceEpoch:"7",revision:s.revision,
          capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){
          if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("wrong read scope");
          return structuredClone(catalog);
        }
        if(c!=="edit_team_catalog"||p.scope.workspaceId!=="1"||p.scope.workspaceEpoch!=="7"||p.scope.expectedRevision!==s.revision||
          p.edit.taskId!=="4"||p.edit.expectedTaskRevision!==t.modifiedRevision)throw Error("wrong edit scope");
        const rev=++s.revision;catalog.revision=rev;t.modifiedRevision=rev;
        if(p.edit.type==="start-human-task"&&rev===6){t.manualStartedRevision=rev;t.status="manual-in-progress"}
        else if(p.edit.type==="cancel-human-task"&&rev===7){t.manualCanceledRevision=rev;t.status="manual-canceled"}
        else throw Error("unexpected synthetic edit");
        return {requestId:String(rev),disposition:"committed",snapshot:structuredClone(catalog)};
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));
    await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    assert.equal(await page.locator("#team-setup").isVisible(),true);
    assert.equal(await page.locator("#team-setup-enable").isVisible(),false);
    assert.equal(await page.locator("#team-catalog").isVisible(),false);
    await page.locator("#team-setup-refresh").click();await page.locator("#team-setup-enable").waitFor();
    await page.locator("#team-setup-enable").focus();await page.keyboard.press("Enter");
    await page.getByText("原生团队目录已启用。请读取所选工作区目录。",{exact:true}).waitFor();
    await page.locator("#catalog-refresh").click();
    const waitRev=async rev=>page.waitForFunction(value=>document.getElementById("catalog-status").textContent===value,"原生目录已核验 · 版本 "+rev);
    await waitRev(5);
    assert.equal(await page.locator("#catalog-start-human-task-5").count(),0);
    await page.locator("#catalog-start-human-task-4").focus();await page.keyboard.press("Enter");
    await page.getByText("记录人工任务已开始",{exact:true}).waitFor();
    assert.equal(await page.locator("#catalog-save").evaluate(e=>document.activeElement===e),true);
    await page.keyboard.press("Enter");await waitRev(6);
    await page.getByText("人工任务 · 人工进行中（本地记录）",{exact:true}).waitFor();
    assert.equal(await page.locator("#catalog-edit-task-4").isDisabled(),true);
    await page.locator("#catalog-cancel-human-task-4").click();
    await page.getByRole("button",{name:"确认取消",exact:true}).click();await waitRev(7);
    await page.getByText("人工任务 · 人工已取消（依赖仍未满足）",{exact:true}).waitFor();
    await page.getByText("计划执行任务 · 等待依赖",{exact:true}).waitFor();
    assert.equal(await page.locator("#catalog-cancel-human-task-4").count(),0);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    const writes=await page.evaluate(()=>window.__teamProduct.calls.filter(x=>x.c==="enable_team_catalog"||x.c==="edit_team_catalog"||x.c==="queue_run"||x.c==="send_model_message"));
    assert.deepEqual(writes,[{c:"enable_team_catalog",p:{expectedRevision:5}},
      {c:"edit_team_catalog",p:{scope:{workspaceId:"1",workspaceEpoch:"7",expectedRevision:5},edit:{type:"start-human-task",taskId:"4",expectedTaskRevision:5}}},
      {c:"edit_team_catalog",p:{scope:{workspaceId:"1",workspaceEpoch:"7",expectedRevision:6},edit:{type:"cancel-human-task",taskId:"4",expectedTaskRevision:6}}}]);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();
    console.log("PIXH synthetic ordinary team opt-in/manual lifecycle PASS (not native execution)",width);
  }
  // Native sidebar history: real browser navigation/keyboard with a scoped
  // synthetic host; browser notes remain separate and no model is called.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Same name"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true}};
      const calls=[];window.__history={s,calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript"){
          const w=s.workspaces.find(w=>w.id===s.selectedWorkspaceId);
          if(p.workspaceId!==w.id||p.workspaceEpoch!==w.workspaceEpoch||p.expectedRevision!==s.revision)throw Error("wrong scope");
          return {workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,revision:s.revision,entries:w.id==="1"?[{id:"10",revision:1,role:"user",replyTo:null,text:"Only in old workspace"}]:[],nextAfterRevision:null};
        }
        if(c==="create_workspace"&&p.expectedRevision===2&&p.title==="Same name"){
          s.workspaces.push({id:"2",workspaceEpoch:"8",title:p.title});s.revision++;return;
        }
        if(c==="select_workspace"&&p.expectedRevision===s.revision&&s.workspaces.some(w=>w.id===p.workspaceId&&w.workspaceEpoch===p.workspaceEpoch)){
          s.selectedWorkspaceId=p.workspaceId;s.revision++;return;
        }
        throw Error("unexpected native request");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));
    await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.locator("#transcript-entries article").filter({hasText:"Only in old workspace"}).waitFor();
    if(width<=720)await page.locator("#open-nav").click();
    assert.equal(await page.locator("#native-history").isVisible(),true);
    if(width<=720)assert.equal(await page.evaluate(()=>document.activeElement.id),"native-history-search");
    await page.locator("#native-history-search").fill("no match");
    await page.getByText("没有匹配的工作区名称。",{exact:true}).waitFor();
    await page.locator("#native-history-search").press("Escape");
    assert.equal(await page.locator("#native-history-search").inputValue(),"");
    await page.locator("#native-history-title").fill("Same name");
    await page.locator("#native-history-submit").click();
    await page.waitForFunction(()=>window.__history.s.selectedWorkspaceId==="2"&&document.getElementById("native-history-open-2")?.getAttribute("aria-current")==="true");
    await page.getByText("此工作区尚无原生记录。",{exact:true}).waitFor();assert.equal(await page.locator("#transcript-entries article").filter({hasText:"Only in old workspace"}).count(),0);
    if(width<=720)await page.locator("#open-nav").click();
    await page.getByRole("button",{name:"打开工作区对话 Same name · #1",exact:true}).click();
    await page.locator("#transcript-entries article").filter({hasText:"Only in old workspace"}).waitFor();
    // Same-title records remain distinct and select only exact id+epoch.
    const writes=await page.evaluate(()=>window.__history.calls.filter(({c})=>["create_workspace","select_workspace"].includes(c)));
    assert.deepEqual(writes,[{c:"create_workspace",p:{title:"Same name",expectedRevision:2}},{c:"select_workspace",p:{workspaceId:"2",workspaceEpoch:"8",expectedRevision:3}},{c:"select_workspace",p:{workspaceId:"1",workspaceEpoch:"7",expectedRevision:4}}]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);
    await context.close();console.log("PIXH synthetic scoped native sidebar history PASS",width);
  }
  // Profile lifecycle: only synthetic native consent receipts and real renderer
  // controls, no credential, no provider request and no automatic reconnect.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Profiles"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:false,transcript:true,modelSetup:true,modelDisconnect:true,modelProfileLifecycle:true}};
      const data={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,activeProfileId:"10",activeProfileRevision:3,
        profiles:[{id:"10",revision:3,model:"primary",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"},{id:"11",revision:2,model:"backup",mode:"anonymous",state:"disabled",credentialStatus:"missing"}]};
      const calls=[];window.__lifecycle={s,data,calls,deny:true};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return structuredClone(data);
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:2,entries:[],nextAfterRevision:null};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c!=="set_provider_profile_state")throw Error("unexpected native request");
        const row=data.profiles.find(r=>r.id===p.profileId);
        if(p.expectedCatalogRevision!==data.catalogRevision||row?.revision!==p.profileRevision||row.state===p.state||Object.keys(p).length!==4)throw Error("wrong CAS");
        if(window.__lifecycle.deny)return {status:"denied"};
        row.revision++;row.state=p.state;data.catalogRevision++;
        data.activeProfileId=null;data.activeProfileRevision=null;for(const r of data.profiles)r.credentialStatus="missing";
        return {status:"state-changed",catalogRevision:data.catalogRevision,profileId:row.id,profileRevision:row.revision,state:row.state};
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));
    await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"设置",exact:true}).click();
    const toggle=page.locator("#provider-state-enabled-11");await toggle.waitFor();assert.equal(await toggle.isEnabled(),true);
    await toggle.focus();await page.keyboard.press("Enter");await page.getByText("未批准更改配置状态。",{exact:true}).waitFor();assert.equal(await page.locator("#provider-disconnect").isVisible(),true);
    assert.equal(await page.evaluate(()=>document.activeElement.id),"provider-state-enabled-11","keyboard focus after denied provider change");
    await page.evaluate(()=>window.__lifecycle.deny=false);await toggle.focus();await page.keyboard.press("Enter");
    await page.getByText("配置已恢复可用；模型连接未启用，请明确启用配置。",{exact:true}).waitFor();
    assert.equal(await page.locator("#provider-disconnect").isVisible(),false);
    await page.locator("#provider-state-disabled-11").click();await page.getByText("配置已停用。模型连接已断开。",{exact:true}).waitFor();
    await page.locator("#provider-state-removed-11").focus();await page.keyboard.press("Enter");await page.getByText("配置已移除，不可恢复。模型连接已断开。",{exact:true}).waitFor();
    assert.equal(await page.locator("#provider-state-removed-11").count(),0);
    assert.equal(await page.evaluate(()=>document.activeElement.id),"provider-refresh","removed row falls back to non-destructive readback");
    const writes=await page.evaluate(()=>window.__lifecycle.calls.filter(({c})=>c==="set_provider_profile_state"));
    assert.deepEqual(writes.map(({p})=>[p.expectedCatalogRevision,p.profileRevision,p.state]),[[3,2,"enabled"],[3,2,"enabled"],[4,3,"disabled"],[5,4,"removed"]]);
    assert.ok(await page.evaluate(()=>!window.__lifecycle.calls.some(({c})=>c==="activate_provider_profile"||c==="send_model_message")));
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();
    console.log("PIXH synthetic provider profile lifecycle PASS",width);
  }
  // Markdown presentation only: real DOM from synthetic durable final
  // messages. Malicious content is literal; no HTML/image/link activation.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:3,workspaces:[{id:"1",workspaceEpoch:"7",title:"Markdown fixture"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false,transcript:true,modelSetup:true}};
      const text="# Final response\n- <img src=https://example.invalid/secret>\n- [unsafe](javascript:alert(1))\n```text\n"+"X".repeat(2000)+"\n```";
      window.pixhHost={invoke:async(c,p)=>{
        if(c==="get_snapshot")return s;
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:true,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:3,entries:[{id:"20",revision:1,role:"user",replyTo:null,text:"Plain original question"},{id:"21",revision:2,role:"assistant",replyTo:"20",text}],nextAfterRevision:null};
        throw Error("unexpected command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);const entries=page.locator("#transcript-entries");
    await entries.getByRole("heading",{name:"Final response"}).waitFor();
    assert.equal(await entries.locator("article").first().evaluate(n=>n.firstChild.nodeValue),"Plain original question");
    assert.equal(await entries.locator("img,a,script").count(),0);
    assert.equal(await entries.locator("code").textContent(),"X".repeat(2000));
    await entries.getByRole("button",{name:"复制代码",exact:true}).focus();
    assert.equal(await entries.getByRole("button",{name:"复制代码",exact:true}).evaluate(n=>document.activeElement===n),true);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH safe Markdown presentation PASS",width);
  }
  // Navigation palette uses actual local actions and scoped native readback,
  // never dispatches a provider or agent. Keyboard and touch-size layouts.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Same workspace"},{id:"2",workspaceEpoch:"8",title:"Same workspace"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true}};
      const calls=[];window.__palette={s,calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript"){
          const w=s.workspaces.find(w=>w.id===s.selectedWorkspaceId);
          if(p.workspaceId!==w.id||p.workspaceEpoch!==w.workspaceEpoch||p.expectedRevision!==s.revision)throw Error("wrong scope");
          return {workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,revision:s.revision,entries:[],nextAfterRevision:null};
        }
        if(c==="select_workspace"&&p.expectedRevision===s.revision&&s.workspaces.some(w=>w.id===p.workspaceId&&w.workspaceEpoch===p.workspaceEpoch)){
          s.selectedWorkspaceId=p.workspaceId;s.revision++;return;
        }
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        throw Error("unexpected native request");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    await page.locator("#command-palette-open").click();
    const palette=page.getByRole("dialog",{name:"快速导航"}),q=page.locator("#command-query");
    await palette.waitFor();assert.equal(await q.evaluate(n=>document.activeElement===n),true);
    await q.fill("nothing matches");await page.getByText("没有匹配的命令或记录。",{exact:true}).waitFor();assert.equal(await page.getByRole("option").count(),0);
    await q.fill("Same workspace");assert.equal(await palette.getByRole("option").count(),2);
    await q.press("ArrowDown");assert.equal(await palette.getByRole("option",{selected:true}).textContent(),"Same workspace工作区 #2");
    await q.press("Enter");await page.waitForFunction(()=>window.__palette.s.selectedWorkspaceId==="2");
    await page.locator("#transcript-status").getByText("此工作区尚无原生记录。",{exact:true}).waitFor();
    assert.equal(await palette.isVisible(),false);
    await page.keyboard.press("Control+Shift+p");await palette.waitFor();await q.fill("本地笔记");await q.press("Enter");
    await page.locator("#prompt").fill("Palette actual local note");await page.locator("#prompt").press("Control+Enter");
    await page.getByText("我的记录 · 未发送给模型").waitFor();
    await page.locator("#command-palette-open").click();await q.fill("Palette actual local note");
    assert.equal(await palette.getByRole("option").count(),1);await q.press("Enter");await page.locator("#messages article").filter({hasText:"Palette actual local note"}).waitFor();
    await page.locator("#command-palette-open").click();await q.fill("团队任务");await q.press("Enter");
    await page.locator("#task-title").fill("Palette actual task");await page.locator("#task-owner").fill("Mary fixture");await page.getByRole("button",{name:"创建任务"}).click();
    await page.locator("#command-palette-open").click();await q.fill("Palette actual task");await q.press("Enter");
    assert.equal(await page.getByRole("combobox",{name:"任务状态：Palette actual task · Mary fixture"}).evaluate(n=>document.activeElement===n),true);
    await page.locator("#command-palette-open").click();await q.press("Escape");
    assert.equal(await palette.isVisible(),false);assert.equal(await page.evaluate(()=>document.activeElement.id),"command-palette-open");
    const writes=await page.evaluate(()=>window.__palette.calls.filter(({c})=>!["get_snapshot","get_provider_profiles","read_transcript","get_purge_settings"].includes(c)));
    assert.deepEqual(writes,[{c:"select_workspace",p:{workspaceId:"2",workspaceEpoch:"8",expectedRevision:2}}]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH actual quick navigation palette PASS (synthetic native scope)",width);
  }
  // Model identity is separately visible from terminal response status. The
  // actual synthetic profile transition is explicitly invoked, never a send.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Current workspace"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:true,teams:false,transcript:true,modelSetup:true,modelDisconnect:true}};
      const data={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,activeProfileId:"10",activeProfileRevision:3,
        profiles:[{id:"10",revision:3,model:"first-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"},{id:"11",revision:2,model:"second-model",mode:"anonymous",state:"enabled",credentialStatus:"missing"}]};
      const calls=[];window.__contextModel={s,data,calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return structuredClone(data);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:2,entries:[],nextAfterRevision:null};
        if(c==="activate_provider_profile"&&p.expectedCatalogRevision===3&&p.profileId==="11"&&p.profileRevision===2&&p.credential===null){
          data.catalogRevision++;data.activeProfileId="11";data.activeProfileRevision=3;
          data.profiles[0].credentialStatus="missing";data.profiles[1].credentialStatus="anonymous";data.profiles[1].revision=3;
          return {status:"activated",catalogRevision:4,profileId:"11",profileRevision:3};
        }
        throw Error("unexpected command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);const chip=page.locator("#transcript-model-selection");
    await page.getByText("当前模型：first-model · #10 / v3",{exact:true}).waitFor();
    assert.equal(await page.locator("#transcript-scope").textContent(),"Current workspace · #1");
    await page.locator("#model-open-settings").click();
    assert.equal(await page.evaluate(()=>document.activeElement.id),"provider-choice");
    await page.locator("#provider-choice").selectOption("11");await page.locator("#provider-activate-submit").click();
    await page.getByText("模型配置已启用，发送前仍需原生确认。",{exact:true}).waitFor();
    await page.locator("#provider-open-chat").click();
    await page.getByText("当前模型：second-model · #11 / v3",{exact:true}).waitFor();
    assert.equal(await chip.isVisible(),true);assert.equal(await page.locator("#transcript-scope").textContent(),"Current workspace · #1");
    assert.equal(await page.locator("#model-send").isVisible(),true);
    const writes=await page.evaluate(()=>window.__contextModel.calls.filter(({c})=>!["get_snapshot","get_provider_profiles","read_transcript","get_purge_settings"].includes(c)));
    assert.deepEqual(writes,[{c:"activate_provider_profile",p:{expectedCatalogRevision:3,profileId:"11",profileRevision:2,credential:null}}]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH persistent verified model context PASS",width);
  }
  // A fresh model-only desktop has no native workspace. All setup and
  // navigation commands here are a synthetic IPC fixture, never a provider
  // request or proof of an OS consent dialog.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:800}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:0,workspaces:[],selectedWorkspaceId:null,runs:[],capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,modelProfileLifecycle:true}};
      const data={runtimeEnabled:false,transcriptBody:false,sessionUncertain:false,catalogRevision:null,activeProfileId:null,activeProfileRevision:null,profiles:[]};
      const calls=[];window.__onboarding={s,data,calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return structuredClone(data);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="enable_model_runtime"&&p.expectedRevision===0&&!s.capabilities.runtime){
          s.capabilities.runtime=true;data.runtimeEnabled=true;data.transcriptBody=true;data.catalogRevision=0;
          return {status:"enabled",revision:0,transcriptBody:true};
        }
        if(c==="create_provider_profile"&&p.expectedCatalogRevision===0&&p.endpoint==="https://example.invalid/v1/chat/completions"&&p.model==="fixture-model"&&p.mode==="anonymous"&&p.credential===null&&p.transport==="public-https"){
          data.catalogRevision=3;data.activeProfileId="1";data.activeProfileRevision=3;
          data.profiles=[{id:"1",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous",transport:"public-https"}];
          return {status:"activated",catalogRevision:3,profileId:"1",profileRevision:3};
        }
        throw Error("unexpected native command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);
    const modelSettings=page.locator("#model-open-settings");
    await modelSettings.getByText("启用模型服务",{exact:true}).waitFor();
    assert.equal(await page.locator("#model-send").isVisible(),false);
    // Provider CTA must override the last unrelated settings category.
    await page.locator("#mode-tab-settings").click();
    await page.locator('[data-settings-filter="security"]').click();
    assert.equal(await page.locator("#provider-enable").isHidden(),true);
    await page.locator("#mode-tab-project").click();
    await modelSettings.click();assert.equal(await page.evaluate(()=>document.activeElement.id),"provider-enable");
    assert.equal(await page.locator('[data-settings-filter="providers"]').getAttribute("aria-pressed"),"true");
    await page.locator("#provider-enable").click();await page.getByText("原生模型服务已启用。",{exact:true}).waitFor();
    await page.locator("#provider-endpoint").fill("https://example.invalid/v1/chat/completions");
    await page.locator("#provider-model").fill("fixture-model");
    await page.locator("#provider-mode").selectOption("anonymous");
    await page.locator("#provider-create-submit").click();
    await page.getByText("模型配置已启用，发送前仍需原生确认。",{exact:true}).waitFor();
    const workspace=page.locator("#provider-open-chat");assert.equal(await workspace.textContent(),"创建原生工作区");
    await workspace.click();await page.locator("#native-workspace-title").waitFor();
    assert.equal(await page.evaluate(()=>document.activeElement.id),"native-workspace-title");
    await page.getByText("原生工作区可用；当前服务未提供团队执行能力。",{exact:true}).waitFor();
    assert.equal(await page.locator('[data-native-action="queue"]').isEnabled(),false);
    const writes=await page.evaluate(()=>window.__onboarding.calls.filter(({c})=>!["get_snapshot","get_provider_profiles","get_purge_settings"].includes(c)));
    assert.deepEqual(writes,[{c:"enable_model_runtime",p:{expectedRevision:0}},{c:"create_provider_profile",p:{expectedCatalogRevision:0,endpoint:"https://example.invalid/v1/chat/completions",model:"fixture-model",mode:"anonymous",credential:null,transport:"public-https"}}]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH model-only onboarding navigation PASS (synthetic IPC)",width);
  }
  // Existing Team page: setup → model runtime → member configuration.
  // Synthetic IPC exactly mirrors the native DTO; no dispatch or model call.
  for(const [width,lost] of [[1280,false],[390,false],[320,false],[390,true]]){
    const context=await browser.newContext({viewport:{width,height:850}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team workspace"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:false,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamExecutionSetup:true}};
      const calls=[],bindings=[];const catalog={workspaceId:"1",workspaceEpoch:"7",revision:8,members:[{id:"4",kind:"agent-seat",name:"Planner",roleLabel:"Plan",configRevision:3},{id:"5",kind:"human",name:"Reviewer",roleLabel:"Review",configRevision:4}],tasks:[]};
      let execution=false;window.__execution={s,calls,bindings,deny:true,lost:false};
      const teams=()=>s.capabilities.teamCatalog===true,
        setup=()=>({revision:s.revision,teamEnabled:teams(),bodyStorage:teams(),teamStorage:teams(),runtimeEnabled:s.capabilities.runtime}),
        exec=()=>({revision:s.revision,teamEnabled:teams(),executionStorage:execution,executionSetupEnabled:execution,runtimeEnabled:s.capabilities.runtime,teamExecution:false}),
        profiles=()=>({runtimeEnabled:s.capabilities.runtime,transcriptBody:teams(),sessionUncertain:false,catalogRevision:s.capabilities.runtime?3:null,
          profiles:s.capabilities.runtime?[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"missing"}]:[],activeProfileId:null,activeProfileRevision:null});
      const checkScope=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("bad scope")};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_provider_profiles")return profiles();
        if(c==="read_transcript"){checkScope(p);return {workspaceId:"1",workspaceEpoch:"7",revision:s.revision,entries:[],nextAfterRevision:null}}
        if(c==="get_team_catalog_setup")return setup();
        if(c==="enable_team_catalog"&&!teams()&&!s.capabilities.runtime&&p.expectedRevision===8){
          s.capabilities.teamCatalog=true;s.capabilities.teamManualLifecycle=true;const {runtimeEnabled,...receipt}=setup();return {status:"enabled",...receipt};
        }
        if(c==="get_team_execution_setup")return exec();
        if(c==="enable_team_execution_setup"&&teams()&&!execution&&!s.capabilities.runtime&&p.expectedRevision===8){
          execution=true;return {status:"enabled",revision:8,executionStorage:true,executionSetupEnabled:true,teamExecution:false};
        }
        if(c==="enable_model_runtime"&&execution&&!s.capabilities.runtime&&p.expectedRevision===8){
          s.capabilities.runtime=true;return {status:"enabled",revision:8,transcriptBody:true};
        }
        if(c==="get_team_catalog_capabilities"&&teams())return {schema:1,workspaceId:"1",workspaceEpoch:"7",revision:s.revision,capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"&&teams()){checkScope(p);return structuredClone(catalog)}
        if(c==="read_team_member_profiles"&&execution){checkScope(p);return {workspaceId:"1",workspaceEpoch:"7",revision:s.revision,bindings:structuredClone(bindings),teamExecution:false}}
        if(c==="bind_team_member_profile"&&execution&&s.capabilities.runtime){
          checkScope(p);if(p.memberId!=="4"||p.memberRevision!==3||p.expectedBindingRevision!==null||p.expectedProviderCatalogRevision!==3||p.profileId!=="10"||p.profileRevision!==3||Object.keys(p).length!==9)throw Error("bad binding");
          if(window.__execution.deny)return {status:"denied",revision:s.revision};
          catalog.revision=++s.revision;const binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:s.revision,
            providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};bindings.push(binding);
          if(window.__execution.lost)throw Error("synthetic lost binding acknowledgement");
          return {status:"bound",revision:s.revision,binding,teamExecution:false};
        }
        throw Error("unexpected native request");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    const nav=async(name)=>{if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name,exact:true}).click()};
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();await nav("团队任务");
    await page.locator("#team-execution-refresh").click();await page.getByText("请先启用原生团队目录。",{exact:true}).waitFor();
    assert.equal(await page.locator("#team-execution-enable").isVisible(),false);
    await page.locator("#team-setup-refresh").click();await page.locator("#team-setup-enable").click();await page.getByText("原生团队目录已启用。请读取所选工作区目录。",{exact:true}).waitFor();
    await page.locator("#team-execution-refresh").click();await page.locator("#team-execution-enable").click();await page.getByText("执行配置已启用；现在可启用模型服务，再读取成员绑定。",{exact:true}).waitFor();
    await page.locator("#team-member-profiles summary").click();await page.locator("#team-member-profiles-refresh").click();
    await page.getByText("已读取成员绑定。启用模型服务并读取模型配置后，可选择已启用的配置。",{exact:true}).waitFor();
    assert.equal(await page.locator("#team-member-profile-save").isDisabled(),true);
    await nav("设置");await page.locator("#provider-enable").click();await page.getByText("原生模型服务已启用。",{exact:true}).waitFor();
    await nav("团队任务");await page.locator("#team-member-profiles-refresh").click();
    await page.locator("#team-member-choice").selectOption("4");
    assert.equal(await page.locator("#team-member-choice option[value='5']").count(),0);
    await page.locator("#team-profile-choice").selectOption("10");
    await page.locator("#team-member-profile-save").click();await page.locator("#team-member-profiles-status").getByText("未批准绑定成员模型配置。",{exact:true}).waitFor();
    await page.evaluate(lost=>{window.__execution.deny=false;window.__execution.lost=lost},lost);await page.locator("#team-member-profile-save").click();
    if(lost){
      await page.getByText("绑定操作结果尚未核验。仅可读取，不会自动重试。",{exact:true}).waitFor();
      await page.locator("#team-member-profiles-refresh").click();
      await page.getByText("绑定操作结果尚未核验。仅可读取，不会自动重试。",{exact:true}).waitFor();
    }else await page.locator("#team-member-profiles-status").getByText("成员模型绑定已核验；启动前仍需重新核验，尚未运行。",{exact:true}).waitFor();
    await page.getByText("fixture-model · #10 / v3 · 配置已记录，启动前仍需核验",{exact:true}).waitFor();
    assert.equal(await page.locator("#team-member-profile-save").isDisabled(),true);
    const writes=await page.evaluate(()=>window.__execution.calls.filter(({c})=>c.startsWith("enable_")||c==="bind_team_member_profile"||c==="send_model_message"||c==="queue_run"));
    assert.deepEqual(writes.map(({c})=>c),["enable_team_catalog","enable_team_execution_setup","enable_model_runtime","bind_team_member_profile","bind_team_member_profile"]);
    assert.deepEqual(writes.at(-1).p,{workspaceId:"1",workspaceEpoch:"7",expectedRevision:8,memberId:"4",memberRevision:3,expectedBindingRevision:null,expectedProviderCatalogRevision:3,profileId:"10",profileRevision:3});
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH synthetic native member model configuration PASS (not execution)",width);
  }
  // True capability, actual UI against a synthetic native protocol only.
  // Worker may finish before renderer readback; never repeat a mutation.
  for(const [width,lost,disconnect] of [[1280,false,false],[390,false,false],[320,true,false],[390,false,true]]){
    const context=await browser.newContext({viewport:{width,height:850}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team workspace"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamExecutionSetup:true,teamExecutionActions:true,teamCatalog:true,teamManualLifecycle:true}};
      const calls=[],member={id:"4",kind:"agent-seat",name:"Planner",roleLabel:"Plan",configRevision:3},
        task={id:"5",kind:"planned-execution",title:"Plan task",description:"Prepare plan",assignee:"4",assignmentRevision:6,dependencies:[],dependencyRevision:5,modifiedRevision:6,manualCompletedRevision:null,status:"execution-prerequisites-met",blockedBy:[]},
        binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:7,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
      let row=null,connected=true;
      window.__action={calls,deny:true,lost:false};
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("wrong scope")};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,
          profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:connected?"anonymous":"missing"}],activeProfileId:connected?"10":null,activeProfileRevision:connected?3:null};
        if(c==="forget_provider_credential"){if(!connected||p.expectedCatalogRevision!==3||p.profileId!=="10"||p.profileRevision!==3)throw Error();connected=false;return {status:"disconnected",catalogRevision:3,profileId:"10",profileRevision:3}}
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_team_catalog_setup")return {revision:s.revision,teamEnabled:true,bodyStorage:true,teamStorage:true,runtimeEnabled:true};
        if(c==="get_team_execution_setup")return {revision:s.revision,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:true,teamExecution:false};
        if(c==="get_team_catalog_capabilities")return {schema:1,...scope(),capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){check(p);return {...scope(),members:[member],tasks:[task]}}
        if(c==="read_team_member_profiles"){check(p);return {...scope(),bindings:[binding],teamExecution:false}}
        if(c==="read_team_execution"){check(p);if(p.taskId!=="5")throw Error();return row?{...row,...scope()}:null}
        if(c==="send_team_task"){
          check(p);if(p.taskId!=="5"||p.bindingRevision!==7||row||Object.keys(p).length!==5)throw Error();
          if(window.__action.deny)return {status:"denied",revision:s.revision};
          const revision=s.revision+2;
          s.revision=revision+1;
          s.runs=[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"closed",cancelRequested:false,resultState:"unreviewed"}];
          row={...scope(),taskId:"5",runId:"20",phase:"closed",cancelRequested:false,profileId:"10",profileRevision:3,model:"fixture-model",termination:null,result:{id:"21",body:"<b>fixture result</b>",review:"unreviewed"}};
          if(window.__action.lost)throw Error("lost ACK");
          return {status:"admitted",revision,taskId:"5",runId:"20"};
        }
        if(c==="review_team_result"){
          check(p);if(p.taskId!=="5"||p.runId!=="20"||p.resultId!=="21"||!p.accept||row?.result.review!=="unreviewed")throw Error();
          row.result.review="accepted";s.runs[0].resultState="accepted";s.revision++;
          return {status:"reviewed",revision:s.revision,resultId:"21",accepted:true};
        }
        throw Error("unexpected fixture native command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    await page.locator("#catalog-refresh").click();
    await page.locator("#team-action-read-5").click();
    if(disconnect){
      await page.locator("#team-action-send-5").waitFor();
      if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"设置",exact:true}).click();
      await page.locator("#provider-disconnect").click();await page.getByText("当前模型连接已断开。会话密钥已清除，配置仍保留。",{exact:true}).waitFor();
      if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
      await page.getByText("当前模型连接已变更，请刷新运行状态并重新核验。",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-send-5").count(),0);
      await page.locator("#team-action-read-5").click();
      await page.getByText("无运行记录。请核对模型服务、成员绑定和依赖。",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-send-5").count(),0);
      const writes=await page.evaluate(()=>window.__action.calls.filter(({c})=>["forget_provider_credential","send_team_task"].includes(c)));
      assert.deepEqual(writes.map(({c})=>c),["forget_provider_credential"]);
      assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH Team cached eligibility invalidated by same-revision disconnect PASS");continue;
    }
    await page.locator("#team-action-send-5").click();
    await page.getByText("未批准本次操作。",{exact:true}).waitFor();
    await page.evaluate(lost=>{window.__action.deny=false;window.__action.lost=lost},lost);
    await page.locator("#team-action-send-5").click();
    if(lost){
      await page.getByText("操作结果未确认。仅可读取，重启前不再执行变更。",{exact:true}).waitFor();
      await page.locator("#team-action-read-5").click();
      await page.getByText("<b>fixture result</b>",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-review-accept-5").isDisabled(),true);
    }else{
      await page.getByText("任务运行记录已核验。请以实际结果为准。",{exact:true}).waitFor();
      await page.getByText("<b>fixture result</b>",{exact:true}).waitFor();
      assert.equal(await page.locator(".team-result-body b").count(),0);
      await page.locator("#team-action-review-accept-5").click();
      await page.getByText("审核接受已核验。",{exact:true}).waitFor();
    }
    assert.equal(await page.locator("#team-action-send-5").count(),0);
    const writes=await page.evaluate(()=>window.__action.calls.filter(({c})=>["send_team_task","review_team_result","queue_run","send_model_message"].includes(c)));
    assert.deepEqual(writes.map(({c})=>c),lost?["send_team_task","send_team_task"]:["send_team_task","send_team_task","review_team_result"]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH synthetic native Team action PASS (not real dispatch)",width,lost);
  }
  // Closed C5: authoritative existing route reactivation, then distinct
  // explicit same-member/profile/model binding. Synthetic native receipts,
  // no real provider, key, file, route state edit or process.
  for(const [width,scenario] of [[1280,"warm"],[390,"cold"],[320,"missing-eligibility"]]){
    const context=await browser.newContext({viewport:{width,height:900}});
    await context.addInitScript(scenario=>{
      let runtime=scenario!=="cold",team=runtime,execution=runtime,catalogRevision=4,activateCalls=0;
      const caps={runtime,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,modelProfileLifecycle:true,
        modelDiscovery:true,teamSetup:true,teamCatalog:team,teamManualLifecycle:team,teamExecutionSetup:true,teamExecutionActions:true,projectReadOnly:true,
        storageCompatibleV7ProjectInitial:true,projectTaskExecution:true,projectTaskMutationBlocked:false,projectTaskSetupAllowed:false,
        projectTaskRunIdle:true,projectTaskReactivationAllowed:true};
      const s={schema:1,revision:16,workspaces:[{id:"1",workspaceEpoch:"7",title:"C5 historical"}],selectedWorkspaceId:"1",
        runs:[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"closed",cancelRequested:false,resultState:"accepted"}],capabilities:caps};
      const row=(id,revision,eligible,state="enabled")=>({id,revision,model:"fixture-model",mode:"anonymous",state,credentialStatus:"missing",transport:"local-loopback-anonymous",projectReactivationEligible:eligible});
      const profiles=[row("10",4,true),row("11",2,false),row("12",2,false,"disabled")];
      if(scenario==="missing-eligibility")delete profiles[1].projectReactivationEligible;
      let activeProfileId=null,activeProfileRevision=null;
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const members=[{id:"4",kind:"agent-seat",name:"Bound",roleLabel:"Plan",configRevision:3},{id:"6",kind:"agent-seat",name:"Unbound",roleLabel:"Plan",configRevision:5}];
      let binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:7,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
      const calls=[];window.__reactivation={calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:runtime,transcriptBody:true,sessionUncertain:false,catalogRevision:runtime?catalogRevision:null,profiles:runtime?structuredClone(profiles):[],activeProfileId,activeProfileRevision};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript")return {...scope(),entries:[],nextAfterRevision:null};
        if(c==="get_team_catalog_setup")return {revision:s.revision,teamEnabled:team,bodyStorage:true,teamStorage:true,runtimeEnabled:runtime};
        if(c==="enable_team_catalog"){
          if(team||runtime||p.expectedRevision!==s.revision)throw Error();team=true;caps.teamCatalog=caps.teamManualLifecycle=true;
          return {status:"enabled",revision:s.revision,bodyStorage:true,teamStorage:true,teamEnabled:true};
        }
        if(c==="get_team_execution_setup")return {revision:s.revision,teamEnabled:team,executionStorage:true,executionSetupEnabled:execution,runtimeEnabled:runtime,teamExecution:false};
        if(c==="enable_team_execution_setup"){
          if(!team||execution||runtime||p.expectedRevision!==s.revision)throw Error();execution=true;
          return {status:"enabled",revision:s.revision,executionStorage:true,executionSetupEnabled:true,teamExecution:false};
        }
        if(c==="enable_model_runtime"){
          if(!team||!execution||runtime||p.expectedRevision!==s.revision)throw Error();runtime=true;caps.runtime=true;
          return {status:"enabled",revision:s.revision,transcriptBody:true};
        }
        if(c==="get_team_catalog_capabilities")return {schema:1,...scope(),capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog")return {...scope(),members,tasks:[]};
        if(c==="read_team_member_profiles")return {...scope(),bindings:[binding],teamExecution:false};
        if(c==="activate_provider_profile"){
          if(Object.keys(p).length!==5||p.expectedCatalogRevision!==catalogRevision||p.profileId!=="10"||p.profileRevision!==profiles[0].revision||
            p.credential!==null||p.transport!=="local-loopback-anonymous"||!runtime)throw Error("invalid existing route activation");
          activateCalls++;if(scenario==="warm"&&activateCalls===1)return {status:"denied"};
          profiles[0].revision++;catalogRevision++;activeProfileId="10";activeProfileRevision=profiles[0].revision;profiles[0].credentialStatus="anonymous";
          return {status:"activated",catalogRevision,profileId:"10",profileRevision:activeProfileRevision};
        }
        if(c==="bind_team_member_profile"){
          if(Object.keys(p).length!==9||p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision||p.memberId!=="4"||p.memberRevision!==3||
            p.expectedBindingRevision!==binding.bindingRevision||p.expectedProviderCatalogRevision!==catalogRevision||p.profileId!=="10"||p.profileRevision!==activeProfileRevision)throw Error("invalid existing binding");
          s.revision++;binding={...binding,bindingRevision:s.revision,providerCatalogRevision:catalogRevision,profileRevision:activeProfileRevision};
          return {status:"bound",revision:s.revision,binding,teamExecution:false};
        }
        throw Error("unexpected native command "+c);
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(scenario==="cold"){
      await page.locator("#mode-tab-settings").click();await page.locator('[data-settings-filter="providers"]').click();
      await page.locator("#provider-refresh").click();
      await page.getByText("请先读取并确认当前原生团队目录和执行配置已启用，再启用项目模式的模型服务。不会自动启用。",{exact:true}).waitFor();
      assert.equal(await page.locator("#provider-enable").isEnabled(),false);
      await page.locator("#provider-c5-setup-guide").click();
      assert.equal(await page.evaluate(()=>document.activeElement.id),"team-setup-refresh");
      assert.ok(await page.evaluate(()=>!window.__reactivation.calls.some(({c})=>c==="enable_model_runtime")));
      await page.locator("#team-setup-refresh").click();await page.locator("#team-setup-enable").click();
      await page.getByText("原生团队目录已启用。请读取所选工作区目录。",{exact:true}).waitFor();
      await page.locator("#team-execution-refresh").click();await page.locator("#team-execution-enable").click();
      await page.getByText("执行配置已启用；现在可启用模型服务，再读取成员绑定。",{exact:true}).waitFor();
    }
    await page.locator("#mode-tab-settings").click();await page.locator('[data-settings-filter="providers"]').click();await page.locator("#provider-refresh").click();
    if(scenario==="cold"){await page.locator("#provider-enable").click();await page.getByText("原生模型服务已启用。",{exact:true}).waitFor();}
    assert.equal(await page.locator("#provider-create").isVisible(),false);
    assert.equal(await page.locator("#provider-disconnect").isVisible(),false);
    assert.equal(await page.locator("#model-discovery").isVisible(),false);
    assert.equal(await page.locator("#provider-list button").count(),0);
    if(scenario==="missing-eligibility"){
      assert.equal(await page.locator("#provider-activate-submit").isEnabled(),false);
    }else{
      await page.locator("#provider-choice option[value='10']").waitFor({state:"attached"});
      assert.equal(await page.locator("#provider-choice option[value='11']").count(),0);
      assert.equal(await page.locator("#provider-choice option[value='12']").count(),0);
      await page.locator("#provider-choice").selectOption("10");await page.locator("#provider-activate-submit").click();
      if(scenario==="warm"){
        await page.getByText("未批准模型配置，未发送请求。",{exact:true}).waitFor();
        await page.locator("#provider-activate-submit").click();
      }
      await page.getByText("同一既有配置已重新启用并核验。请在团队配置中明确更新同一席位的模型绑定；未自动发送任务。",{exact:true}).waitFor();
      await page.locator("#mode-tab-team").click();await page.locator("#team-execution-refresh").click();
      await page.locator("#team-member-profiles summary").click();await page.locator("#team-member-profiles-refresh").click();
      await page.locator("#team-member-choice option[value='4']").waitFor({state:"attached"});
      assert.equal(await page.locator("#team-member-choice option[value='6']").count(),0);
      assert.equal(await page.locator("#team-profile-choice option[value='11']").count(),0);
      await page.locator("#team-member-choice").selectOption("4");await page.locator("#team-profile-choice").selectOption("10");
      await page.locator("#team-member-profile-save").click();
      await page.waitForFunction(()=>document.getElementById("team-member-profiles-status").textContent==="成员模型绑定已核验；启动前仍需重新核验，尚未运行。");
      assert.equal(await page.locator("#team-member-profile-save").isEnabled(),false);
    }
    const calls=await page.evaluate(()=>window.__reactivation.calls);
    const writes=calls.filter(({c})=>["activate_provider_profile","bind_team_member_profile","create_provider_profile","set_provider_profile_state","forget_provider_credential","discover_provider_models","send_model_message","send_project_task","send_team_wave"].includes(c));
    assert.deepEqual(writes.map(({c})=>c),scenario==="missing-eligibility"?[]:scenario==="warm"?["activate_provider_profile","activate_provider_profile","bind_team_member_profile"]:["activate_provider_profile","bind_team_member_profile"]);
    assert.ok(calls.every(({p})=>!p||!Object.keys(p).some(key=>["endpoint","approved","rootPath"].includes(key))));
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH closed C5 reactivation PASS (synthetic IPC)",width,scenario);
  }
  // C5 only: actual typed native setup, one explicit send, independent local
  // cancellation and exact final-ledger readbacks. Synthetic IPC, no real
  // model, OS approval, file read or disclosure.
  for(const [width,scenario] of [[1280,"completed"],[390,"denied"],[320,"cancel"],[390,"lost"],[320,"absent"],[390,"review-lost"],[390,"deny-cancel-retry"],[320,"cancel-before"],[390,"stale-cancel-c5"],[320,"stale-cancel-read-failed"],[390,"stale-cancel-link-lost"]]){
    const context=await browser.newContext({viewport:{width,height:900}});
    await context.addInitScript(scenario=>{
      const caps={runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,
        teamSetup:true,teamCatalog:true,teamManualLifecycle:true,teamExecutionSetup:true,teamExecutionActions:true,projectReadOnly:true};
      if(scenario!=="absent")Object.assign(caps,{storageCompatibleV7ProjectInitial:true,projectTaskExecution:true,projectTaskMutationBlocked:false,projectTaskSetupAllowed:true,projectTaskRunIdle:true,projectTaskReactivationAllowed:false});
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"C5"},{id:"2",workspaceEpoch:"8",title:"Other"}],selectedWorkspaceId:"1",runs:[],capabilities:caps};
      const task={id:"5",kind:"planned-execution",title:"Project fixture",description:"Fixture only",assignee:"4",assignmentRevision:6,dependencies:[],dependencyRevision:5,modifiedRevision:6,manualCompletedRevision:null,status:"execution-prerequisites-met",blockedBy:[]};
      const member={id:"4",kind:"agent-seat",name:"Fixture seat",roleLabel:"Plan",configRevision:3};
      const calls=[];let release=null,stage=null,cancelled=false,grantReady=false,reviewState="unreviewed",reviewId=null,reviewCalls=0,staleCancel=false,failedLink=false;
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const actualStatus=()=>stage?{...scope(),runId:"20",stage,cancelObserved:cancelled&&stage==="closed-unknown",revocationObserved:false,resultId:stage==="completed"?"21":null,review:reviewState,reviewId}:null;
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("scope changed")};
      window.__c5={calls,grant(){grantReady=true},waiting:()=>!!release,finish(){if(!release)throw Error("not waiting");release();release=null}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles"){
          if(caps.projectTaskMutationBlocked||caps.projectTaskSetupAllowed===false)throw Error("mutable provider catalog refused");
          return {runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous",transport:"local-loopback-anonymous"}],activeProfileId:"10",activeProfileRevision:3};
        }
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_team_catalog_capabilities")return {schema:1,...scope(),capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){check(p);return {...scope(),tasks:[task],members:[member]}}
        if(scenario==="absent")throw Error("unexpected C5 command");
        if(c==="get_project_task_setup"){
          check(p);if(Object.keys(p).length!==3||caps.projectTaskMutationBlocked)throw Error();
          return {revision:s.revision,projectExecution:caps.projectTaskRunIdle,grantReady:grantReady&&caps.projectTaskRunIdle};
        }
        if(c==="send_project_task"){
          check(p);if(Object.keys(p).length!==4||p.taskId!=="5"||!grantReady||s.runs.length)throw Error();
          if(scenario==="denied")return {status:"denied-before-admission",...scope(),taskId:"5"};
          if(["deny-cancel-retry","cancel-before"].includes(scenario)){
            caps.projectTaskMutationBlocked=true;caps.projectTaskSetupAllowed=false;caps.projectTaskRunIdle=false;cancelled=false;
            await new Promise(resolve=>release=resolve);
            caps.projectTaskMutationBlocked=false;caps.projectTaskSetupAllowed=true;caps.projectTaskRunIdle=true;
            return {status:scenario==="cancel-before"?"cancelled-before-admission":"denied-before-admission",...scope(),taskId:"5"};
          }
          s.revision+=2;caps.projectTaskMutationBlocked=true;caps.projectTaskSetupAllowed=false;caps.projectTaskRunIdle=false;
          s.runs.push({id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"});stage="local-result-recorded";
          await new Promise(resolve=>release=resolve);
          s.revision+=5;caps.projectTaskMutationBlocked=false;caps.projectTaskRunIdle=true;caps.projectTaskReactivationAllowed=true;
          stage=cancelled?"closed-unknown":"completed";s.runs[0].phase="closed";s.runs[0].cancelRequested=cancelled;s.runs[0].resultState=cancelled?"none":"unreviewed";
          if(scenario==="lost")throw Error("lost acknowledgement");
          return {status:stage,...scope(),taskId:"5",runId:"20",...(cancelled?{}:{resultId:"21"})};
        }
        if(c==="cancel_project_task"){
          check(p);if(Object.keys(p).length!==4||p.taskId!=="5"||!caps.projectTaskMutationBlocked||cancelled)throw Error();
          if(scenario.startsWith("stale-cancel")&&!staleCancel){staleCancel=true;const expectedRevision=s.revision;s.revision++;
            return {status:"stale-no-request",...scope(),taskId:"5",expectedRevision};}
          cancelled=true;return {status:"local-cancellation-requested",...scope(),taskId:"5"};
        }
        if(c==="read_project_task_link"){
          if(staleCancel&&scenario==="stale-cancel-read-failed"&&!failedLink){failedLink=true;throw Error("synthetic one-time read failure");}
          if(staleCancel&&scenario==="stale-cancel-link-lost"&&stage==="local-result-recorded")return {...scope(),taskId:"5",run:null};
          check(p);if(Object.keys(p).length!==4||p.taskId!=="5")throw Error();
          return {...scope(),taskId:"5",run:actualStatus()};
        }
        if(c==="review_project_task_result"){
          check(p);if(Object.keys(p).length!==7||p.taskId!=="5"||p.runId!=="20"||p.resultId!=="21"||p.decision!=="accept"||
            stage!=="completed"||reviewState!=="unreviewed")throw Error();
          reviewCalls++;
          if(scenario==="completed"&&reviewCalls===1)return {status:"denied",...scope(),taskId:"5",runId:"20",resultId:"21",review:reviewState,reviewId};
          reviewState="accepted";reviewId="22";s.revision++;s.runs[0].resultState="accepted";
          if(scenario==="review-lost")throw Error("lost review acknowledgement");
          return {status:"reviewed",...scope(),taskId:"5",runId:"20",resultId:"21",review:reviewState,reviewId};
        }
        if(c==="read_project_task_status"){
          check(p);if(Object.keys(p).length!==4||p.runId!=="20"||!stage)throw Error();
          return actualStatus();
        }
        if(c==="read_project_task_result"){
          check(p);if(Object.keys(p).length!==4||p.runId!=="20"||stage!=="completed")throw Error();
          return {...scope(),runId:"20",resultId:"21",text:"<b>Fixture final</b>"};
        }
        throw Error("unexpected native command "+c);
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(scenario!=="absent"){
      assert.equal(await page.locator("#transcript-input").isEnabled(),false);
      assert.equal(await page.locator("#model-send").isVisible(),false);
      assert.equal(await page.locator("#native-history-open-2").isEnabled(),false);
    }
    await page.locator("#mode-tab-team").click();
    const panel=page.locator("#project-task"),verify=page.locator("#project-task-verify"),send=page.locator("#project-task-send"),read=page.locator("#project-task-read"),link=page.locator("#project-task-link-read");
    if(scenario==="absent")assert.equal(await panel.isVisible(),false);
    else{
      assert.equal(await panel.isVisible(),true);
      assert.equal(await page.locator("#native-workspace-title").count(),0);
      assert.equal(await page.locator('[data-native-action="queue"]').isEnabled(),false);
      await page.locator("#catalog-refresh").click();
      await page.locator("#project-task-choice").selectOption("5");
      await verify.click();await page.getByText("尚未核验到有效项目授权；请在项目文件中明确授权后重新读取。",{exact:true}).waitFor();
      assert.equal(await send.isEnabled(),false);
      await page.evaluate(()=>window.__c5.grant());await verify.click();
      await page.waitForFunction(()=>!document.getElementById("project-task-send").disabled);
      await send.focus();await page.keyboard.press("Enter");
      if(["deny-cancel-retry","cancel-before"].includes(scenario)){
        // An explicit denied-before-admission receipt plus unchanged actual
        // snapshot and null typed binding retire only that local cancel key.
        for(let attempt=0;attempt<2;attempt++){
          await page.waitForFunction(()=>window.__c5.waiting());
          const cancel=page.locator("#project-task-cancel");assert.equal(await cancel.isEnabled(),true);await cancel.click();
          await page.getByText("原生已接收本地取消请求；不代表已持久记录或远端已停止。",{exact:true}).waitFor();
          await page.evaluate(()=>window.__c5.finish());
          await page.getByText(scenario==="cancel-before"?"已核验在准入前取消；未记录本次项目任务运行，不会自动重发。":"未批准初次请求；未记录本次项目任务运行。",{exact:true}).waitFor();
          if(attempt===0){await verify.click();await page.waitForFunction(()=>!document.getElementById("project-task-send").disabled);await send.click();}
        }
      }else if(scenario==="denied"){
        await page.getByText("未批准初次请求；未记录本次项目任务运行。",{exact:true}).waitFor();
        assert.equal(await page.locator("#project-task-result").isVisible(),false);
      }else{
        await page.waitForFunction(()=>window.__c5.waiting());
        assert.equal(await send.isEnabled(),false);
        await link.click();await page.getByText("实际运行 #20 · 已记录本机结果（不代表已披露）",{exact:true}).waitFor();
        assert.equal(await page.locator("#project-task-result").isVisible(),false);
        if((scenario==="cancel"||scenario.startsWith("stale-cancel"))){
          await page.locator("#project-task-cancel").click();
          if(scenario.startsWith("stale-cancel")){
            if(scenario!=="stale-cancel-c5"){
              await page.getByText("已确认本次未发出本地取消请求，但当前活动任务未核验；不会自动重复，请读取实际状态。",{exact:true}).waitFor();
              assert.equal(await page.locator("#project-task-cancel").isEnabled(),false);
              await link.click();
              if(scenario==="stale-cancel-link-lost"){
                await page.locator("#project-task-link-read").waitFor();
                await page.waitForFunction(()=>!document.getElementById("project-task-link-read").disabled);
                assert.equal(await page.locator("#project-task-cancel").isEnabled(),false);
                assert.equal(await page.evaluate(()=>window.__c5.calls.filter(({c})=>c==="cancel_project_task").length),1);
              }else await page.getByText("实际运行 #20 · 已记录本机结果（不代表已披露）",{exact:true}).waitFor();
            }
            if(scenario!=="stale-cancel-link-lost"){
              await page.getByText("本次未发出本地取消请求；已核验同一活动任务，可重新明确请求取消。不会自动重试。",{exact:true}).waitFor();
              assert.equal(await page.evaluate(()=>window.__c5.calls.filter(({c})=>c==="cancel_project_task").length),1);
              assert.equal(await page.locator("#project-task-cancel").isEnabled(),true);
              await page.locator("#project-task-cancel").click();
            }
          }
          if(scenario!=="stale-cancel-link-lost")await page.getByText("原生已接收本地取消请求；不代表已持久记录或远端已停止。",{exact:true}).waitFor();
          assert.equal(await page.locator("#project-task-cancel").isEnabled(),false);
        }
        await page.evaluate(()=>window.__c5.finish());
        if(scenario==="lost"){
          await page.getByText("项目任务原生状态未确认。只读取核对，不重复发送。 本次项目任务结果未确认。请读取真实运行；不会自动重发。",{exact:true}).waitFor();
          assert.equal(await send.isEnabled(),false);
          await link.click();await page.locator("#project-task-result").waitFor();
          await page.getByText("已核验所选任务的实际终态记录；不会重发原请求。",{exact:true}).waitFor();
          assert.equal(await send.isEnabled(),false);
        }else if(scenario==="stale-cancel-link-lost"){
          await page.locator("#project-task-result").waitFor();
          assert.equal(await page.locator("#project-task-result-body").textContent(),"<b>Fixture final</b>");
        }else if((scenario==="cancel"||scenario.startsWith("stale-cancel"))){
          await page.getByText("本地运行已关闭；远端结果不确定，未生成虚构回复。",{exact:true}).waitFor();
          assert.equal(await page.locator("#project-task-result").isVisible(),false);
          await page.getByText("已观察到原生取消记录；不代表远端已停止。",{exact:true}).waitFor();
        }else{
          await page.locator("#project-task-result").waitFor();
          assert.equal(await page.locator("#project-task-result-body").textContent(),"<b>Fixture final</b>");
          assert.equal(await page.locator("#project-task-result-body b").count(),0);
          const accept=page.locator("#project-task-review-accept");
          await accept.click();
          if(scenario==="completed"){
            await page.getByText("未批准本次审核；实际结果保持未审核。",{exact:true}).waitFor();await accept.click();
            await page.getByText("已核验实际结果接受记录。",{exact:true}).waitFor();
          }else if(scenario==="review-lost"){
            await page.getByText("审核结果未确认；只读取核对，不自动重发。",{exact:true}).waitFor();
            assert.equal(await accept.isEnabled(),false);await link.click();
            await page.getByText("已核验所选任务的实际审核记录；未重发审核。",{exact:true}).waitFor();
          }
          await page.getByText("实际结果已接受 · 审核 #22",{exact:true}).waitFor();
        }
      }
    }
    const calls=await page.evaluate(()=>window.__c5.calls);
    const writes=calls.filter(({c})=>["send_project_task","cancel_project_task","review_project_task_result","send_model_message","send_team_task","send_team_wave","append_user_message","queue_run","create_workspace","select_workspace","choose_project_root","read_project_text"].includes(c));
    assert.deepEqual(writes.map(({c})=>c),scenario==="absent"?[]:scenario==="cancel"?["send_project_task","cancel_project_task"]:["deny-cancel-retry","cancel-before"].includes(scenario)?["send_project_task","cancel_project_task","send_project_task","cancel_project_task"]:scenario==="stale-cancel-link-lost"?["send_project_task","cancel_project_task"]:scenario.startsWith("stale-cancel")?["send_project_task","cancel_project_task","cancel_project_task"]:scenario==="completed"?["send_project_task","review_project_task_result","review_project_task_result"]:scenario==="review-lost"?["send_project_task","review_project_task_result"]:["send_project_task"]);
    assert.ok(calls.every(({p})=>!p||!Object.keys(p).some(key=>["approved","grantId","rootPath","credential","toolArguments"].includes(key))));
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("Fixture final")),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH native C5 project workbench PASS (synthetic IPC)",width,scenario);
  }
  // Native LSP workbench uses exact synthetic local owner DTOs only.
  // No process launch, files, shell, actual LSP server, OS consent or model.
  for(const [width,scenario] of [[1280,"normal"],[390,"denied"],[320,"lost"],[390,"stop-selecting"],[320,"absent"],[390,"stale-fence"],[320,"no-workspace"]]){
    const context=await browser.newContext({viewport:{width,height:900}});
    await context.addInitScript(scenario=>{
      const s={schema:1,revision:8,workspaces:scenario==="no-workspace"?[]:[{id:"1",workspaceEpoch:"7",title:"LSP"}],selectedWorkspaceId:scenario==="no-workspace"?null:"1",runs:[],
        capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true,...(scenario==="absent"?{}:{nativeLsp:true})}};
      const calls=[];let phase="idle",document=null,session=0,originRevision=8,release=null;
      const idle=()=>({phase:"idle",sessionId:null,workspaceId:null,workspaceEpoch:null,revision:null,document:null,hoverSupported:false});
      const status=()=>phase==="idle"?idle():{phase,sessionId:String(session),workspaceId:"1",workspaceEpoch:"7",revision:originRevision,document,hoverSupported:["active","document_ready"].includes(phase)};
      const check=(p,hasSession=true)=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==(hasSession?originRevision:s.revision)||
        (hasSession&&p.sessionId!==String(session)))throw Error("incorrect native LSP scope")};
      window.__lsp={calls,waiting:()=>!!release,advance(){s.revision++}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:s.revision,entries:[],nextAfterRevision:null};
        if(scenario==="absent")throw Error("unexpected language-service call");
        if(c==="get_native_lsp_status"){if(Object.keys(p).length)throw Error();return status()}
        if(c==="start_native_lsp"){
          check(p,false);if(Object.keys(p).length!==3||phase!=="idle")throw Error();session++;originRevision=s.revision;
          if(scenario==="denied")throw "native LSP approval denied";
          if(scenario==="stop-selecting"){
            phase="selecting";await new Promise(resolve=>release=resolve);release=null;throw "native LSP cancelled";
          }
          phase="active";if(scenario==="lost")throw Error("lost start acknowledgement");return status();
        }
        if(c==="choose_native_lsp_document"){
          check(p);if(Object.keys(p).length!==4||phase!=="active")throw Error();
          phase="document_ready";document="src/fixture.rs";return status();
        }
        if(c==="query_native_lsp_hover"){
          check(p);if(Object.keys(p).length!==6||phase!=="document_ready"||p.line!==0||p.character!==2)throw Error();
          return {sessionId:String(session),workspaceId:"1",workspaceEpoch:"7",revision:originRevision,line:0,character:2,text:"<b>literal hover</b>"};
        }
        if(c==="stop_native_lsp"){
          check(p);if(Object.keys(p).length!==4||phase==="idle")throw Error();
          phase="idle";document=null;if(release){release();release=null}
          return {phase:"idle",stoppedSessionId:String(session),workspaceId:"1",workspaceEpoch:"7",revision:originRevision,cleanupConfirmed:true};
        }
        throw Error("unexpected native command");
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    await page.locator("#mode-tab-settings").click();
    await page.locator('[data-settings-filter="security"]').click();
    const card=page.locator("#native-lsp-card"),read=page.locator("#native-lsp-read"),start=page.locator("#native-lsp-start"),choose=page.locator("#native-lsp-document"),stop=page.locator("#native-lsp-stop");
    const lspCalls=()=>page.evaluate(()=>window.__lsp.calls.filter(({c})=>c.includes("native_lsp")));
    assert.deepEqual(await lspCalls(),[]); // opening settings never starts or reads
    if(scenario==="absent")assert.equal(await card.isVisible(),false);
    else{
      await card.waitFor();assert.equal(await start.isEnabled(),false);
      assert.equal(await page.locator("#native-lsp-status").getAttribute("aria-label"),"请读取当前原生语言服务状态。");
      await read.focus();await page.keyboard.press("Enter");
      await page.getByText("当前原生未开启会话。只依据实际状态，不自动执行。",{exact:true}).waitFor();
      assert.equal(await page.locator("#native-lsp-status").getAttribute("aria-label"),"当前原生未开启会话。只依据实际状态，不自动执行。");
      if(scenario==="no-workspace"){assert.equal(await start.isEnabled(),false);}
      else{
        assert.equal(await start.isEnabled(),true);await start.focus();await page.keyboard.press("Enter");
        if(scenario==="denied"){
          await page.getByText("未批准原生语言服务操作。 请读取实际会话状态核对，不自动重试。",{exact:true}).waitFor();
          assert.equal(await start.isEnabled(),false);await read.click();
          await page.getByText("当前原生未开启会话。只依据实际状态，不自动执行。",{exact:true}).waitFor();
          assert.equal(await start.isEnabled(),true);
        }else if(scenario==="stop-selecting"){
          await page.waitForFunction(()=>window.__lsp.waiting());
          assert.equal(await stop.isVisible(),false);
          await read.click();await page.getByText("原生正在选择或确认进程。 等待原生操作回执；不会自动重发。",{exact:true}).waitFor();
          assert.equal(await stop.isEnabled(),true);await stop.click();
          await page.getByText("原生已确认停止原会话并完成清理。",{exact:true}).waitFor();
          assert.equal(await start.isEnabled(),true);
        }else if(scenario==="stale-fence"){
          await page.getByText("实际语言服务会话已核验。独立文档选择仍需原生确认。",{exact:true}).waitFor();
          await page.evaluate(()=>window.__lsp.advance());await page.locator("#mode-tab-team").click();
          await page.locator('[data-native-action="refresh"]').click();await page.locator("#mode-tab-settings").click();
          assert.equal(await choose.isVisible(),false);assert.equal(await stop.isEnabled(),true);await stop.click();
          await page.getByText("原生已确认停止原会话并完成清理。",{exact:true}).waitFor();
        }else{
          if(scenario==="lost"){
            await page.getByText("原生语言服务操作结果未确认。 请读取实际会话状态核对，不自动重试。",{exact:true}).waitFor();
            assert.equal(await start.isEnabled(),false);await read.click();
            await page.getByText("原生进程已核验；尚未打开文档。只依据实际状态，不自动执行。",{exact:true}).waitFor();
          }else await page.getByText("实际语言服务会话已核验。独立文档选择仍需原生确认。",{exact:true}).waitFor();
          assert.equal(await start.isEnabled(),false);assert.equal(await choose.isEnabled(),true);await choose.click();
          await page.getByText("已核验原生打开的选定文档。不会自动查询。",{exact:true}).waitFor();
          await page.locator("#native-lsp-character").fill("2");await page.locator("#native-lsp-hover").click();
          await page.locator("#native-lsp-hover-result").waitFor();
          assert.equal(await page.locator("#native-lsp-hover-text").textContent(),"<b>literal hover</b>");
          assert.equal(await page.locator("#native-lsp-hover-text b").count(),0);
          await page.locator('[data-settings-filter="data"]').click();
          assert.equal(await page.locator("#native-lsp-hover-text").textContent(),"");
          await page.locator('[data-settings-filter="security"]').click();assert.equal(await page.locator("#native-lsp-hover-result").isVisible(),false);
          await stop.click();await page.getByText("原生已确认停止原会话并完成清理。",{exact:true}).waitFor();
        }
      }
    }
    const calls=await lspCalls(),actions=calls.filter(({c})=>c!=="get_native_lsp_status");
    const expected=["absent","no-workspace"].includes(scenario)?[]:scenario==="denied"?["start_native_lsp"]:
      ["stop-selecting","stale-fence"].includes(scenario)?["start_native_lsp","stop_native_lsp"]:["start_native_lsp","choose_native_lsp_document","query_native_lsp_hover","stop_native_lsp"];
    assert.deepEqual(actions.map(({c})=>c),expected);
    assert.ok(calls.every(({p})=>!p||!Object.keys(p).some(key=>["path","command","args","approved","text","credential"].includes(key))));
    if(scenario==="stale-fence")assert.equal(actions.at(-1).p.expectedRevision,8);
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("literal hover")),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH native LSP workbench PASS (synthetic IPC)",width,scenario);
  }
  // Combined capability navigation: real renderer routes only, no action,
  // permission, trust, provider request or hidden-platform inference.
  for(const [width,mode] of [[1280,"text"],[390,"owned"],[320,"metadata"],[390,"offline"]]){
    const context=await browser.newContext({viewport:{width,height:850}});
    if(mode!=="offline")await context.addInitScript(mode=>{
      const calls=[];
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Fixture"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:false,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,
          modelDiscovery:true,pluginManagement:true,teamSetup:true,teamCatalog:false,teamExecutionSetup:true,teamExecutionActions:true,
          teamExecutionWave:true,teamWaveMutationBlocked:false,
          ...(mode==="metadata"?{projectMetadata:true}:{projectReadOnly:true,...(mode==="owned"?{projectOwnedArea:true}:{})})}};
      window.__nativeNav={calls};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:true,sessionUncertain:false,catalogRevision:0,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:8,entries:[],nextAfterRevision:null};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        throw Error("unexpected capability navigation call "+c);
      }};
    },mode);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);
    if(mode!=="offline")await page.getByText("原生状态已读取",{exact:true}).waitFor();
    const security=async()=>{await page.locator("#mode-tab-settings").click();await page.locator('[data-settings-filter="security"]').click()};
    await security();
    const nav=page.locator("#native-feature-nav-card");
    if(mode==="offline")assert.equal(await nav.isVisible(),false);
    else{
      assert.equal(await nav.isVisible(),true);
      assert.equal(await nav.locator("button").count(),7);
      const status=label=>page.locator("#capability-status-list .status-kv-row").filter({has:page.locator("dt",{hasText:label})}).locator("dd");
      assert.equal(await status("模型运行时").textContent(),"未启用");
      assert.equal(await status("原生签名插件管理").textContent(),"支持 · 需信任");
      assert.equal(await status("显式并发任务批次").textContent(),"支持 · 需确认");
      const project=nav.locator("#native-feature-open-project");
      assert.equal(await project.getAttribute("aria-label"),mode==="metadata"?"打开项目目录信息":mode==="owned"?"打开已有私有项目文件夹":"打开受控只读项目");
      await nav.locator("#native-feature-open-models").click();
      assert.equal(await page.locator('[data-settings-filter="providers"]').getAttribute("aria-pressed"),"true");
      assert.equal(await page.locator("#provider-refresh").isVisible(),true);
      await security();
      await nav.locator("#native-feature-open-discovery").click();
      assert.equal(await page.locator("#model-discovery").isVisible(),false); // runtime not enabled; feature support is not active
      await security();
      await project.click();
      assert.equal(await page.locator("#project-files").evaluate(n=>n.open),true);
      await security();await nav.locator("#native-feature-open-wave").click();
      assert.equal(await page.locator("#team-setup-refresh").isVisible(),true);
      assert.equal(await page.evaluate(()=>document.activeElement.id),"team-setup-refresh");
      assert.equal(await page.locator("#team-wave-send").isVisible(),false); // no team catalog/runtime
      await security();await nav.locator("#native-feature-open-plugins").click();
      assert.equal(await page.locator('[data-settings-filter="plugins"]').getAttribute("aria-pressed"),"true");
      assert.equal(await page.locator("#plugin-management-card").isVisible(),true);
      const calls=await page.evaluate(()=>window.__nativeNav.calls.map(({c})=>c));
      assert.ok(calls.every(c=>["get_snapshot","get_provider_profiles","read_transcript","get_purge_settings"].includes(c)));
    }
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH combined capability navigator PASS (synthetic IPC)",width,mode);
  }
  // Explicit wave selection -> native batch receipt -> actual ordered
  // readback; individual cancel/review retain the original scoped API.
  // Synthetic fixture only, no actual provider or native OS confirmation.
  for(const [width,scenario] of [[1280,"six"],[390,"denied"],[320,"unknown"],[390,"absent"],[390,"cold"],[390,"stale-cancel"],[320,"stale-read-fail"],[1280,"follow"],[390,"follow-hidden"],[320,"follow-corrupt"],[390,"follow-limit"],[390,"follow-cas"]]){
    const context=await browser.newContext({viewport:{width,height:850}});
    await context.addInitScript(scenario=>{
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team"},{id:"2",workspaceEpoch:"8",title:"Other"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamExecutionSetup:true,teamExecutionActions:true,teamCatalog:true,teamManualLifecycle:true,...(scenario==="absent"?{}:{teamExecutionWave:true,teamWaveMutationBlocked:false})}};
      const member={id:"4",kind:"agent-seat",name:"Shared seat",roleLabel:"Plan",configRevision:3},
        binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:7,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
      const tasks=Array.from({length:7},(_,i)=>({id:String(i+5),kind:"planned-execution",title:"Wave task "+(i+5),description:"Fixture only",assignee:"4",assignmentRevision:6,
        dependencies:i===6?["5"]:[],dependencyRevision:5,modifiedRevision:6,manualCompletedRevision:null,status:i===6?"dependency-blocked":"execution-prerequisites-met",blockedBy:i===6?["5"]:[]}));
      const rows=new Map(),calls=[];let staleOnce=false,failRead=false,advanceRead=false;
      // Deterministic local timer harness: only the existing 2-second
      // read-follow timer is virtualized, no native outcomes or calls.
      const timers=new Map();let nextTimer=1000000;
      const set=window.setTimeout.bind(window),clear=window.clearTimeout.bind(window);
      window.setTimeout=(fn,ms,...args)=>{if(ms!==2000)return set(fn,ms,...args);const id=nextTimer++;timers.set(id,()=>fn(...args));return id};
      window.clearTimeout=id=>{if(!timers.delete(id))clear(id)};const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("wrong scope")};
      const actual=id=>rows.has(id)?{...rows.get(id),...scope()}:null;
      const close=(id,cancelled=false)=>{
        const row=rows.get(id),run=s.runs.find(item=>item.id===row.runId);
        row.phase=run.phase="closed";row.cancelRequested=run.cancelRequested=cancelled;
        row.termination=cancelled?"remote-outcome-unknown":null;
        row.result=cancelled?null:{id:String(Number(row.runId)+100),body:"Fixture result "+id,review:"unreviewed"};
        run.resultState=cancelled?"none":"unreviewed";s.revision++;
      };
      if(scenario==="cold"){
        s.capabilities.teamWaveMutationBlocked=true;
        s.runs.push({id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"});
        rows.set("5",{taskId:"5",runId:"20",phase:"dispatch-uncertain",cancelRequested:false,profileId:"10",profileRevision:3,model:"fixture-model",termination:null,result:null});
      }
      window.__wave={calls,restoreReads(){failRead=false},timerCount:()=>timers.size,tick(){const entry=timers.entries().next().value;if(!entry)throw Error("no pending timer");timers.delete(entry[0]);entry[1]()},
        corrupt(){rows.get("5").result.body="Tampered terminal body";s.revision++},advanceRead(){advanceRead=true},
        complete(){for(const [id,row] of rows)if(row.phase!=="closed")close(id,row.cancelRequested);s.capabilities.teamWaveMutationBlocked=false}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_provider_profiles"&&s.capabilities.teamWaveMutationBlocked===true)throw Error("actor refuses catalog while wave owned");
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"}],activeProfileId:"10",activeProfileRevision:3};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_team_catalog_setup")return {revision:s.revision,teamEnabled:true,bodyStorage:true,teamStorage:true,runtimeEnabled:true};
        if(c==="get_team_execution_setup")return {revision:s.revision,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:true,teamExecution:false};
        if(c==="get_team_catalog_capabilities")return {schema:1,...scope(),capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){check(p);return {...scope(),members:[member],tasks}}
        if(c==="read_team_member_profiles"){check(p);return {...scope(),bindings:[binding],teamExecution:false}}
        if(c==="read_team_execution"){check(p);if(failRead)throw Error("readback unavailable");return actual(p.taskId)}
        if(c==="read_team_wave"){check(p);if(advanceRead){advanceRead=false;s.revision++;throw "native team revision changed"}if(scenario==="absent"||Object.keys(p).length!==4||p.taskIds.length<1||p.taskIds.length>6)throw Error();return {...scope(),rows:p.taskIds.map(taskId=>({taskId,execution:actual(taskId)}))}}
        if(c==="send_team_wave"){
          check(p);if(Object.keys(p).length!==4||rows.size||p.tasks.some(x=>Object.keys(x).length!==2||x.bindingRevision!==7)||p.tasks.length!==(["six","follow"].includes(scenario)?6:2)||p.tasks.some((x,i)=>x.taskId!==String(i+5)))throw Error("unexpected wave payload");
          if(scenario==="denied")return {status:"denied",revision:s.revision};
          if(scenario==="absent")throw Error();
          const expected=s.revision,runs=p.tasks.map((task,i)=>({taskId:task.taskId,runId:String(20+i),armRevision:expected+2*(i+1)}));
          s.revision+=2*runs.length;
          for(const item of runs){s.runs.push({id:item.runId,workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"});
            rows.set(item.taskId,{taskId:item.taskId,runId:item.runId,phase:"dispatch-uncertain",cancelRequested:false,profileId:"10",profileRevision:3,model:"fixture-model",termination:null,result:null})}
          s.capabilities.teamWaveMutationBlocked=true;const revision=s.revision;close("5"); // actual result can settle before renderer reads admission.
          if(scenario==="unknown")throw Error("lost ACK");
          return {status:"admitted",workspaceId:"1",workspaceEpoch:"7",revision,runs};
        }
        if(c==="cancel_team_task"){
          check(p);const row=rows.get(p.taskId);if(!row||p.taskId!=="6"||p.runId!==row.runId||row.cancelRequested||row.phase!=="dispatch-uncertain")throw Error();
          if(scenario.startsWith("stale")&&!staleOnce){staleOnce=true;const expectedRevision=s.revision;s.revision++;failRead=scenario==="stale-read-fail";
            return {status:"stale",expectedRevision};}
          row.cancelRequested=true;s.runs.find(r=>r.id===row.runId).cancelRequested=true;s.revision++;
          return {status:"requested",revision:s.revision};
        }
        if(c==="review_team_result"){
          check(p);const row=rows.get(p.taskId);if(!row||p.taskId!=="5"||p.runId!==row.runId||p.resultId!==row.result.id||!p.accept||s.runs.some(r=>r.phase!=="closed"))throw Error();
          row.result.review="accepted";s.runs.find(r=>r.id===row.runId).resultState="accepted";s.revision++;
          return {status:"reviewed",revision:s.revision,resultId:row.result.id,accepted:true};
        }
        throw Error("unexpected native command");
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    await page.locator("#mode-tab-team").click();await page.locator("#catalog-refresh").click();
    await page.getByText(scenario==="cold"?"仍有未结束的原生任务，团队目录暂为只读。":"原生目录已核验 · 版本 8",{exact:true}).waitFor();
    const send=page.locator("#team-wave-send"),verify=page.locator("#team-wave-verify");
    if(scenario==="absent")assert.equal(await page.locator("#team-wave").isVisible(),false);
    else if(scenario==="cold"){
      assert.equal(await send.isEnabled(),false);
      assert.equal(await page.locator("#native-workspace-title").isEnabled(),false);
      assert.equal(await page.locator("#native-history-open-2").isEnabled(),false);
      assert.equal(await page.locator("#native-history-open-1").isEnabled(),true);
      await page.locator("#mode-tab-project").click();
      await page.getByText("团队批次尚未确认结束；暂不能保存或发送原生对话。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-input").isEnabled(),false);
      await page.locator("#mode-tab-settings").click();
      assert.equal(await page.locator("#provider-refresh").isEnabled(),false);
      assert.equal(await page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="get_provider_profiles").length),0);
    }else{
      assert.equal(await send.isEnabled(),false);
      await page.locator("#team-wave-select-5").focus();await page.keyboard.press("Space");
      assert.equal(await page.locator("#team-wave-select-5").isChecked(),true);
      assert.equal(await page.evaluate(()=>document.activeElement.id),"team-wave-select-5");
      if(scenario==="denied"){
        await page.locator("#team-wave-select-11").check();await verify.click();
        await page.getByText("计划依赖尚未审核接受",{exact:true}).waitFor();
        assert.equal(await send.isEnabled(),false);
        await page.locator("#team-wave-select-11").uncheck();
      }
      await page.locator("#team-wave-select-6").check();
      if(["six","follow"].includes(scenario)){
        for(const id of [7,8,9,10])await page.locator("#team-wave-select-"+id).check();
        assert.equal(await page.locator("#team-wave-select-11").isEnabled(),false);
      }
      assert.equal(await send.isEnabled(),false);await verify.click();
      await page.waitForFunction(()=>!document.getElementById("team-wave-send").disabled);
      assert.equal(await page.evaluate(()=>window.__wave.calls.some(({c})=>c==="send_team_wave")),false);
      await send.click();
      if(scenario==="denied"){
        await page.getByText("未批准本次批次操作；未启动所选任务。",{exact:true}).waitFor();
        assert.equal(await page.locator("#team-wave-open-5").count(),0);
      }else if(scenario==="unknown"){
        await page.getByText("批次操作结果未确认；只可读取核对，不自动重发，请重启应用后再执行变更。",{exact:true}).waitFor();
        await verify.click();await page.locator("#team-wave-open-6").waitFor();
        assert.equal(await send.isEnabled(),false);
        await page.locator("#team-wave-open-6").click();await page.locator("#team-action-cancel-6").waitFor();
        assert.equal(await page.locator("#team-action-cancel-6").isEnabled(),false);
        await page.evaluate(()=>window.__wave.complete());await verify.click();
        assert.equal(await page.locator("#native-workspace-title").isEnabled(),false);
        assert.equal(await send.isEnabled(),false);
      }else if(scenario.startsWith("stale")){
        await page.getByText("本批 2 项任务的运行记录已核验。以实际状态为准，未自动安排依赖。",{exact:true}).waitFor();
        await page.locator("#team-wave-open-6").click();await page.locator("#team-action-cancel-6").focus();await page.keyboard.press("Enter");
        const cancelCalls=()=>page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="cancel_team_task").length);
        if(scenario==="stale-read-fail"){
          await page.getByText("本次取消未记录；实际运行状态未核验，请手动读取。",{exact:true}).waitFor();
          assert.equal(await cancelCalls(),1);
          await page.evaluate(()=>window.__wave.restoreReads());
          await page.locator('[data-native-action="refresh"]').click();await page.locator("#catalog-refresh").click();await verify.click();
          await page.locator("#team-wave-open-6").click();
        }else{
          await page.getByText("状态已变化，本次取消未记录；请核对实际状态后重新选择。",{exact:true}).first().waitFor();
          assert.equal(await cancelCalls(),1);
        }
        await page.waitForFunction(()=>document.getElementById("team-action-cancel-6")&&!document.getElementById("team-action-cancel-6").disabled);
        assert.equal(await cancelCalls(),1);
        await page.locator("#team-action-cancel-6").click();
        await page.getByText("取消请求已记录，不代表远端已停止。",{exact:true}).waitFor();
        assert.equal(await cancelCalls(),2);
      }else if(scenario.startsWith("follow")){
        await page.getByText("本批 "+(scenario==="follow"?6:2)+" 项任务的运行记录已核验。以实际状态为准，未自动安排依赖。",{exact:true}).waitFor();
        const timerCount=()=>page.evaluate(()=>window.__wave.timerCount());
        const tick=()=>page.evaluate(()=>window.__wave.tick());
        const batchReads=()=>page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="read_team_wave").length);
        await page.waitForFunction(()=>window.__wave.timerCount()===1);
        if(scenario==="follow"){
          await page.locator("#team-wave-open-6").click();await page.locator("#team-action-cancel-6").click();
          await page.getByText("取消请求已记录，不代表远端已停止。",{exact:true}).waitFor();
          const prior=await batchReads(),single=await page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="read_team_execution").length);
          assert.equal(await timerCount(),1);await tick();await page.waitForFunction(()=>window.__wave.timerCount()===1);
          await page.getByText("正在自动核对本批实际状态；不会自动重试。",{exact:true}).waitFor();
          assert.equal(await batchReads(),prior+1);
          assert.equal(await page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="read_team_execution").length),single);
          await page.evaluate(()=>window.__wave.complete());await tick();
          await page.getByText("本批全部实际终态已核验；可分别读取或审核。",{exact:true}).waitFor();
          assert.equal(await timerCount(),0);
          assert.equal(await page.locator("#team-wave-results li").count(),6);
          assert.equal(await page.locator("#team-wave-results li").filter({hasText:"实际结果 #"}).count(),5);
          assert.equal(await page.locator("#team-wave-results li").filter({hasText:"远端结果未知"}).count(),1);
          await page.locator("#team-wave-open-5").click();await page.getByText("Fixture result 5",{exact:true}).waitFor();
        }else if(scenario==="follow-hidden"){
          await page.locator("#mode-tab-settings").click();assert.equal(await timerCount(),0);
          const before=await batchReads();await page.locator("#mode-tab-team").click();
          await page.getByText("已暂停批次自动核对；返回后请手动刷新实际状态。",{exact:true}).waitFor();
          assert.equal(await timerCount(),0);assert.equal(await batchReads(),before);
          await verify.click();await page.waitForFunction(()=>window.__wave.timerCount()===1);
          await page.evaluate(()=>{Object.defineProperty(document,"hidden",{configurable:true,value:true});document.dispatchEvent(new Event("visibilitychange"))});
          assert.equal(await timerCount(),0);
          await page.evaluate(()=>{delete document.hidden;document.dispatchEvent(new Event("visibilitychange"))});
          assert.equal(await timerCount(),0);
        }else if(scenario==="follow-cas"){
          const base=await batchReads();
          await page.evaluate(()=>window.__wave.advanceRead());await tick();
          await page.waitForFunction(()=>window.__wave.timerCount()===1);
          assert.equal(await batchReads(),base+2); // one fresh-revision read-only recheck, no send
          await page.getByText("正在自动核对本批实际状态；不会自动重试。",{exact:true}).waitFor();
        }else if(scenario==="follow-corrupt"){
          await page.evaluate(()=>window.__wave.corrupt());await tick();
          await page.getByText("批次自动核对未完成。请手动刷新实际状态；不会重发请求。",{exact:true}).waitFor();
          assert.equal(await timerCount(),0);assert.equal(await page.locator("#team-wave-results li").filter({hasText:"实际结果 #"}).count(),0);
          await verify.click();await page.getByText("原生状态未确认",{exact:true}).waitFor();
          assert.equal(await page.locator("#team-wave").isVisible(),false);
          assert.equal(await timerCount(),0);
        }else{
          const base=await batchReads();
          for(let i=0;i<60;i++){
            await tick();
            if(i<59)await page.waitForFunction(()=>window.__wave.timerCount()===1);
          }
          await page.getByText("批次自动核对已达上限；请手动刷新实际状态。",{exact:true}).waitFor();
          assert.equal(await timerCount(),0);assert.equal(await batchReads(),base+60);
        }
      }else{
        await page.getByText("本批 6 项任务的运行记录已核验。以实际状态为准，未自动安排依赖。",{exact:true}).waitFor();
        assert.equal(await page.locator("#team-wave-results li").count(),6);
        const profileReads=await page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="get_provider_profiles").length);
        assert.equal(await page.locator("#native-workspace-title").isEnabled(),false);
        assert.equal(await page.locator("#native-workspace-choice").isEnabled(),false);
        assert.equal(await page.locator("[data-native-action=queue]").isEnabled(),false);
        assert.equal(await page.locator("#native-history-open-2").isEnabled(),false);
        assert.equal(await page.locator("#native-history-open-1").isEnabled(),true);
        await page.locator("#native-history-open-1").click();
        await page.getByText("团队批次尚未确认结束；暂不能保存或发送原生对话。",{exact:true}).waitFor();
        assert.equal(await page.locator("#transcript-input").isEnabled(),false);
        await page.locator("#mode-tab-settings").click();
        assert.equal(await page.locator("#provider-refresh").isEnabled(),false);
        assert.equal(await page.locator("#provider-create-submit").isEnabled(),false);
        assert.equal(await page.evaluate(()=>window.__wave.calls.filter(({c})=>c==="get_provider_profiles").length),profileReads);
        await page.locator("#mode-tab-team").click();
        await page.locator("#team-wave-open-6").click();await page.locator("#team-action-cancel-6").click();
        await page.getByText("取消请求已记录，不代表远端已停止。",{exact:true}).waitFor();
        await page.evaluate(()=>window.__wave.complete());await verify.click();
        await page.locator("#team-wave-open-5").waitFor();
        await page.locator("#team-wave-open-5").click();await page.locator("#team-action-review-accept-5").click();
        await page.getByText("审核接受已核验。",{exact:true}).waitFor();
        await verify.click();await page.waitForFunction(()=>!document.getElementById("team-wave-clear").disabled);
        await page.locator("#team-wave-clear").click();
        assert.equal(await send.isEnabled(),false);
        assert.equal(await page.locator("#native-workspace-title").isEnabled(),true);
        assert.equal(await page.locator("#native-history-open-2").isEnabled(),true);
        await page.locator("#mode-tab-settings").click();
        assert.equal(await page.locator("#provider-refresh").isEnabled(),true);
      }
    }
    const calls=await page.evaluate(()=>window.__wave.calls);
    const writes=calls.filter(({c})=>["send_team_wave","cancel_team_task","review_team_result","send_team_task","send_model_message","queue_run","create_workspace","select_workspace","append_user_message","create_provider_profile","activate_provider_profile","forget_provider_credential"].includes(c));
    assert.deepEqual(writes.map(({c})=>c),["absent","cold"].includes(scenario)?[]:scenario==="six"?["send_team_wave","cancel_team_task","review_team_result"]:scenario==="follow"?["send_team_wave","cancel_team_task"]:scenario.startsWith("stale")?["send_team_wave","cancel_team_task","cancel_team_task"]:["send_team_wave"]);
    if(!["absent","cold"].includes(scenario))assert.deepEqual(writes[0].p,{workspaceId:"1",workspaceEpoch:"7",expectedRevision:8,tasks:Array.from({length:["six","follow"].includes(scenario)?6:2},(_,i)=>({taskId:String(i+5),bindingRevision:7}))});
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH team wave PASS (synthetic IPC)",width,scenario);
  }
  // Actual team prerequisite UI: exact synthetic readbacks, actionable
  // navigation only; no implicit binding, mutation, dispatch or provider.
  for(const [width,scenario] of [[1280,"assignment"],[390,"binding"],[320,"model"],[390,"dependency"]]){
    const context=await browser.newContext({viewport:{width,height:850}});
    await context.addInitScript(scenario=>{
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamExecutionSetup:true,teamExecutionActions:true,teamCatalog:true,teamManualLifecycle:true}};
      const member={id:"4",kind:"agent-seat",name:"Planner",roleLabel:"Plan",configRevision:3};
      const task={id:"5",kind:"planned-execution",title:"Plan task",description:"Prepare plan",assignee:"4",assignmentRevision:6,dependencies:[],dependencyRevision:5,modifiedRevision:6,manualCompletedRevision:null,status:"execution-prerequisites-met",blockedBy:[]};
      const dependency={...task,id:"6",title:"Review plan",description:"Earlier task"};
      if(scenario==="assignment"){task.assignee=null;task.status="unassigned"}
      if(scenario==="dependency"){task.dependencies=["6"];task.blockedBy=["6"];task.status="dependency-blocked"}
      const binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:7,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
      const connected=scenario!=="model",calls=[];window.__blockers={calls};
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("wrong scope")};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,
          profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:connected?"anonymous":"missing"}],activeProfileId:connected?"10":null,activeProfileRevision:connected?3:null};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_team_catalog_setup")return {revision:s.revision,teamEnabled:true,bodyStorage:true,teamStorage:true,runtimeEnabled:true};
        if(c==="get_team_execution_setup")return {revision:s.revision,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:true,teamExecution:false};
        if(c==="get_team_catalog_capabilities")return {schema:1,...scope(),capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){check(p);return {...scope(),members:[member],tasks:scenario==="dependency"?[task,dependency]:[task]}}
        if(c==="read_team_member_profiles"){check(p);return {...scope(),bindings:scenario==="binding"?[]:[binding],teamExecution:false}}
        if(c==="read_team_execution"){check(p);if(p.taskId!=="5"&&!(scenario==="dependency"&&p.taskId==="6"))throw Error();return null}
        throw Error("unexpected native mutation or command");
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    await page.locator("#catalog-refresh").click();await page.locator("#team-action-read-5").click();
    const reason={assignment:"请先为此任务分配计划智能体席位。",binding:"负责人的模型绑定缺失或不再匹配当前已连接模型，请重新绑定。",
      model:"尚无已连接的模型；请启用模型服务并连接配置。",dependency:"等待计划依赖：Review plan · #6（实际结果尚未获审核接受）。"}[scenario];
    await page.getByText(reason,{exact:true}).waitFor();
    assert.equal(await page.locator("#team-action-send-5").count(),0);
    if(scenario==="model"){
      await page.locator("#mode-tab-settings").click();
      await page.locator('[data-settings-filter="data"]').click();
      await page.locator("#mode-tab-team").click();
      await page.locator("#catalog-refresh").click();await page.locator("#team-action-read-5").click();
      await page.getByText(reason,{exact:true}).waitFor();
    }
    const next=page.locator("#team-action-blocker-5");assert.equal(await next.isEnabled(),true);await next.click();
    if(scenario==="assignment"){
      await page.locator("#catalog-field-memberId").waitFor();assert.equal(await page.evaluate(()=>document.activeElement.id),"catalog-field-memberId");
    }else if(scenario==="binding"){
      assert.equal(await page.locator("#team-member-profiles").evaluate(e=>e.open),true);
      assert.equal(await page.locator("#team-member-choice").inputValue(),"4");
      assert.equal(await page.locator("#team-profile-choice").inputValue(),"");
      assert.equal(await page.locator("#team-member-profile-save").isEnabled(),false);
      assert.equal(await page.evaluate(()=>document.activeElement.id),"team-profile-choice");
    }else if(scenario==="model"){
      await page.locator("#provider-choice").waitFor();assert.equal(await page.evaluate(()=>document.activeElement.id),"provider-choice");
    }else{
      await page.locator("#team-action-send-6").waitFor();
      assert.equal(await page.evaluate(()=>document.activeElement.id),"team-action-read-6");
    }
    const readOnly=["get_snapshot","get_provider_profiles","get_purge_settings","read_transcript","get_team_catalog_setup","get_team_execution_setup","get_team_catalog_capabilities","read_team_catalog","read_team_member_profiles","read_team_execution"];
    assert.equal(await page.evaluate(readOnly=>window.__blockers.calls.some(({c})=>!readOnly.includes(c)),readOnly),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH team prerequisite guidance PASS (synthetic IPC)",width,scenario);
  }
  // Follow only a selected verified run, through actual typed synthetic
  // phase/readback. No streaming text, auto launch or action replay.
  for(const [width,scenario] of [[1280,"switch"],[390,"cancel"],[320,"failure"]]){
    const context=await browser.newContext({viewport:{width,height:850}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Team"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamExecutionSetup:true,teamExecutionActions:true,teamCatalog:true,teamManualLifecycle:true}};
      const member={id:"4",kind:"agent-seat",name:"Planner",roleLabel:"Plan",configRevision:3};
      const task={id:"5",kind:"planned-execution",title:"Plan task",description:"Prepare plan",assignee:"4",assignmentRevision:6,dependencies:[],dependencyRevision:5,modifiedRevision:6,manualCompletedRevision:null,status:"execution-prerequisites-met",blockedBy:[]};
      const nextTask={...task,id:"6",title:"Dependent task",dependencies:["5"],blockedBy:["5"],status:"dependency-blocked"};
      const binding={workspaceId:"1",workspaceEpoch:"7",memberId:"4",memberRevision:3,bindingRevision:7,providerCatalogRevision:3,profileId:"10",profileRevision:3,model:"fixture-model",requiresRevalidation:true};
      const calls=[];let row=null;
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      window.__follow={calls,fail:false,complete(){
        if(!row||row.phase!=="dispatch-uncertain")throw Error("wrong run");
        ++s.revision;row.phase="closed";s.runs[0].phase="closed";
        if(row.cancelRequested){row.termination="remote-outcome-unknown"}
        else{row.result={id:"21",body:"Verified terminal fixture reply",review:"unreviewed"};s.runs[0].resultState="unreviewed"}
      }};
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("wrong scope")};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,
          profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"}],activeProfileId:"10",activeProfileRevision:3};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_team_catalog_setup")return {revision:s.revision,teamEnabled:true,bodyStorage:true,teamStorage:true,runtimeEnabled:true};
        if(c==="get_team_execution_setup")return {revision:s.revision,teamEnabled:true,executionStorage:true,executionSetupEnabled:true,runtimeEnabled:true,teamExecution:false};
        if(c==="get_team_catalog_capabilities")return {schema:1,...scope(),capabilities:{teamCatalog:true,teamManualLifecycle:true,teamExecution:false,teamReview:false}};
        if(c==="read_team_catalog"){check(p);return {...scope(),members:[member],tasks:[task,nextTask]}}
        if(c==="read_team_member_profiles"){check(p);return {...scope(),bindings:[binding],teamExecution:false}}
        if(c==="read_team_execution"){
          check(p);if(p.taskId==="6")return null;if(p.taskId!=="5"||window.__follow.fail)throw Error("readback unavailable");
          return row?{...structuredClone(row),...scope()}:null;
        }
        if(c==="send_team_task"){
          check(p);if(p.taskId!=="5"||p.bindingRevision!==7||row)throw Error();
          s.revision+=2;
          s.runs=[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"}];
          row={...scope(),taskId:"5",runId:"20",phase:"dispatch-uncertain",cancelRequested:false,profileId:"10",profileRevision:3,model:"fixture-model",termination:null,result:null};
          return {status:"admitted",revision:s.revision,taskId:"5",runId:"20"};
        }
        if(c==="cancel_team_task"){
          check(p);if(p.taskId!=="5"||p.runId!=="20"||!row||row.cancelRequested)throw Error();
          row.cancelRequested=true;s.runs[0].cancelRequested=true;++s.revision;return {status:"requested",revision:s.revision};
        }
        throw Error("unexpected native command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    await page.locator("#catalog-refresh").click();await page.locator("#team-action-read-5").click();
    await page.locator("#team-action-send-5").click();
    await page.getByText("计划执行任务 · 执行结果待确认",{exact:true}).waitFor();
    const count=()=>page.evaluate(()=>window.__follow.calls.filter(({c,p})=>c==="read_team_execution"&&p.taskId==="5").length);
    if(scenario==="switch"){
      await page.locator("#team-action-read-6").click();
      await page.getByText("有未结束的原生任务，请先核对该运行。",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-send-6").count(),0);
      const previous=await count();await page.waitForTimeout(2300);assert.equal(await count(),previous);
      await page.locator("#team-action-read-5").click();
      await page.getByText("当前任务会自动核对实际运行状态；不会自动重试请求。",{exact:true}).waitFor();
      await page.evaluate(()=>window.__follow.complete());
      await page.getByText("Verified terminal fixture reply",{exact:true}).waitFor();
      await page.getByText("计划执行任务 · 已关闭 · 待审核",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-review-accept-5").isEnabled(),true);
    }else if(scenario==="cancel"){
      await page.locator("#team-action-cancel-5").click();
      await page.getByText("取消请求已记录，不代表远端已停止。",{exact:true}).waitFor();
      await page.evaluate(()=>window.__follow.complete());
      await page.getByText("计划执行任务 · 已关闭 · 远端结果未知",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-review-accept-5").count(),0);
      assert.equal(await page.locator(".team-result-body").count(),0);
    }else{
      await page.evaluate(()=>{window.__follow.fail=true});
      await page.getByText("自动核对未完成。请手动刷新运行状态；不会重发请求。",{exact:true}).waitFor();
      assert.equal(await page.locator("#team-action-cancel-5").count(),0);
      assert.equal(await page.locator("#team-action-send-5").count(),0);
      const previous=await count();await page.waitForTimeout(2300);assert.equal(await count(),previous);
    }
    const writes=await page.evaluate(()=>window.__follow.calls.filter(({c})=>["send_team_task","cancel_team_task","review_team_result","send_model_message","queue_run"].includes(c)).map(({c})=>c));
    assert.deepEqual(writes,scenario==="cancel"?["send_team_task","cancel_team_task"]:["send_team_task"]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH selected team status follow PASS (synthetic IPC)",width,scenario);
  }
  // Cold restart recovery is visible with catalog/runtime inactive; only a
  // true native prior cohort can produce a closure action.
  {
    const context=await browser.newContext({viewport:{width:390,height:844}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:10,workspaces:[{id:"1",workspaceEpoch:"7",title:"Prior workspace"}],selectedWorkspaceId:"1",
        runs:[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"}],
        capabilities:{runtime:false,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,teamSetup:true,teamExecutionSetup:true,teamExecutionActions:true}};
      const calls=[],row={workspaceId:"1",workspaceEpoch:"7",revision:10,taskId:"5",runId:"20",phase:"dispatch-uncertain",cancelRequested:false,profileId:"10",profileRevision:3,model:"fixture-model",termination:null,result:null};
      let closed=false;window.__priorAction={calls,deny:true};
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("wrong scope")};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:true,sessionUncertain:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="prior_team_candidates"){check(p);return {...scope(),candidates:closed?[]:[{...row,...scope()}]}}
        if(c==="read_team_execution"){check(p);if(p.taskId!=="5")throw Error();return {...row,...scope()}}
        if(c==="reconcile_prior_team"){
          check(p);if(p.taskId!=="5"||p.runId!=="20"||closed)throw Error();
          if(window.__priorAction.deny)return {status:"denied",revision:s.revision};
          s.revision++;closed=true;s.runs[0].phase="closed";row.phase="closed";row.termination="remote-outcome-unknown";
          return {status:"closed",revision:s.revision,taskId:"5",runId:"20",termination:row.termination};
        }
        throw Error("unexpected native command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    await page.locator("#open-nav").click();await page.getByRole("button",{name:"团队任务",exact:true}).click();
    assert.equal(await page.locator("#team-catalog").isVisible(),false);
    await page.locator("#team-prior-refresh").click();await page.locator("#team-prior-close-5").click();
    await page.locator("#team-prior-close-5").waitFor({state:"visible"});
    await page.evaluate(()=>window.__priorAction.deny=false);await page.locator("#team-prior-close-5").click();
    await page.getByText("已核验本地关闭：远端结果未知。不会自动重发。",{exact:true}).waitFor();
    assert.equal(await page.locator("#team-prior-close-5").count(),0);
    const writes=await page.evaluate(()=>window.__priorAction.calls.filter(({c})=>["reconcile_prior_team","send_team_task","send_model_message"].includes(c)));
    assert.deepEqual(writes.map(({c})=>c),["reconcile_prior_team","reconcile_prior_team"]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH synthetic prior Team recovery PASS (not real dispatch)");
  }
  // Explicit local model transport: synthetic native API only; browser
  // never calls an endpoint, and legacy builds keep their previous form.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(()=>{
      const snap={schema:1,revision:8,workspaces:[{id:"1",workspaceEpoch:"7",title:"Local workspace"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true}};
      const calls=[],metadata={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:2,
        profiles:[{id:"11",revision:2,model:"ineligible-old",mode:"anonymous",state:"enabled",credentialStatus:"missing",transport:"unavailable"}],activeProfileId:null,activeProfileRevision:null};
      window.__localTransport={calls,deny:true};
      const setActive=p=>{metadata.activeProfileId=p.id;metadata.activeProfileRevision=p.revision;p.credentialStatus="anonymous"};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(snap);
        if(c==="get_provider_profiles")return structuredClone(metadata);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:8,entries:[],nextAfterRevision:null};
        if(c==="create_provider_profile"){
          if(p.expectedCatalogRevision!==2||p.endpoint!=="http://127.0.0.1:11434/v1/chat/completions"||p.model!=="fixture-model"||p.mode!=="anonymous"||p.credential!==null||p.transport!=="local-loopback-anonymous"||Object.keys(p).length!==6)throw Error("unexpected local request");
          if(window.__localTransport.deny)return {status:"denied"};
          const row={id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous",transport:"local-loopback-anonymous"};
          metadata.profiles.push(row);metadata.catalogRevision=5;setActive(row);
          return {status:"activated",catalogRevision:5,profileId:"10",profileRevision:3};
        }
        if(c==="forget_provider_credential"){
          if(p.expectedCatalogRevision!==5||p.profileId!=="10"||p.profileRevision!==3)throw Error();
          metadata.profiles.find(x=>x.id==="10").credentialStatus="missing";metadata.activeProfileId=null;metadata.activeProfileRevision=null;
          return {status:"disconnected",catalogRevision:5,profileId:"10",profileRevision:3};
        }
        if(c==="activate_provider_profile"){
          if(p.expectedCatalogRevision!==5||p.profileId!=="10"||p.profileRevision!==3||p.credential!==null||p.transport!=="local-loopback-anonymous"||Object.keys(p).length!==5)throw Error();
          const row=metadata.profiles.find(x=>x.id==="10");row.revision=4;metadata.catalogRevision=6;setActive(row);
          return {status:"activated",catalogRevision:6,profileId:"10",profileRevision:4};
        }
        throw Error("unexpected native command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    if(width<=720)await page.locator("#open-nav").click();await page.getByRole("button",{name:"设置",exact:true}).click();
    assert.equal(await page.locator("#provider-choice option[value='11']").count(),0);
    await page.locator("#provider-endpoint").fill("https://fixture.invalid/v1");await page.locator("#provider-key").fill("synthetic-not-a-real-key");
    await page.locator("#provider-transport").selectOption("local-loopback-anonymous");
    assert.equal(await page.locator("#provider-endpoint").inputValue(),"");assert.equal(await page.locator("#provider-key").inputValue(),"");
    assert.equal(await page.locator("#provider-key").isVisible(),false);assert.equal(await page.locator("#provider-mode").inputValue(),"anonymous");
    await page.locator("#provider-endpoint").fill("http://localhost:11434/v1");await page.locator("#provider-model").fill("fixture-model");
    await page.locator("#provider-create-submit").click();await page.getByText("请输入完整本机 HTTP 地址：127.0.0.1 或 [::1]，非默认显式端口及接口路径。不使用 localhost、密钥、查询参数和片段。",{exact:true}).waitFor();
    assert.equal(await page.evaluate(()=>window.__localTransport.calls.filter(({c})=>c==="create_provider_profile").length),0);
    await page.locator("#provider-endpoint").fill("http://127.0.0.1:11434/v1/chat/completions");await page.locator("#provider-create-submit").click();
    await page.getByText("未批准模型配置，未发送请求。",{exact:true}).waitFor();
    await page.evaluate(()=>window.__localTransport.deny=false);await page.locator("#provider-create-submit").click();
    await page.getByText("模型配置已启用，发送前仍需原生确认。",{exact:true}).waitFor();
    await page.getByText("fixture-model · #10 / v3 · 当前配置 · 本机 HTTP（无需密钥）",{exact:true}).waitFor();
    assert.equal(await page.locator("#provider-activate-key").isVisible(),false);
    await page.locator("#provider-disconnect").click();await page.getByText("当前模型连接已断开。会话密钥已清除，配置仍保留。",{exact:true}).waitFor();
    await page.locator("#provider-choice").selectOption("10");await page.locator("#provider-activate-submit").click();
    await page.getByText("fixture-model · #10 / v4 · 当前配置 · 本机 HTTP（无需密钥）",{exact:true}).waitFor();
    const writes=await page.evaluate(()=>window.__localTransport.calls.filter(({c})=>["create_provider_profile","activate_provider_profile","forget_provider_credential","send_model_message"].includes(c)));
    assert.deepEqual(writes.map(({c})=>c),["create_provider_profile","create_provider_profile","forget_provider_credential","activate_provider_profile"]);
    assert.ok(writes.filter(x=>x.c!=="forget_provider_credential").every(({p})=>p.credential===null&&p.transport==="local-loopback-anonymous"));
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH synthetic explicit local model transport PASS",width);
  }
  // Native read-only project is one disclosure in the existing workspace.
  // Synthetic IPC only: no physical picker/filesystem or model call.
  for(const [width,stale,race,depth,grantRace] of [[1280,false,false,false,false],[390,false,false,false,false],[320,true,false,false,false],[390,false,true,false,false],[320,false,false,true,false],[390,false,false,false,true]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(()=>{
      const snap={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Project workspace"},{id:"2",workspaceEpoch:"9",title:"Other workspace"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:false,teams:true,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,projectReadOnly:true}};
      const calls=[];let grant=null,unblock;
      window.__project={calls,deny:true,stale:false,defer:false,deferGrant:false,depth:false,waiting:false,
        release(){if(!unblock)throw Error("no delayed preview");unblock();unblock=null}};

      const scope=()=>({workspaceId:snap.selectedWorkspaceId,workspaceEpoch:snap.workspaces.find(w=>w.id===snap.selectedWorkspaceId).workspaceEpoch,revision:snap.revision});
      const check=p=>{const current=scope();if(p.workspaceId!==current.workspaceId||p.workspaceEpoch!==current.workspaceEpoch||p.expectedRevision!==current.revision)throw Error("unexpected project scope")};
      const descriptor=()=>grant&&grant.workspaceId===scope().workspaceId?{...grant,...scope()}:null;
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(snap);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,sessionUncertain:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="get_project_grant"){check(p);if(Object.keys(p).length!==3)throw Error();return descriptor()}
        if(c==="choose_project_root"){
          check(p);if(Object.keys(p).length!==3)throw Error("renderer path refused");
          if(window.__project.deny)return {status:"denied"};
          grant={grantId:"22",workspaceId:snap.selectedWorkspaceId,displayName:"fixture-project"};
          if(window.__project.deferGrant){window.__project.waiting=true;await new Promise(resolve=>{unblock=resolve});window.__project.waiting=false}
          return {status:"granted",...descriptor()};
        }
        if(c==="list_project_directory"){
          check(p);if(p.grantId!=="22"||Object.keys(p).length!==5||!descriptor())throw Error();
          const path=p.components.join("/");
          let entries;
          if(window.__project.depth){
            const part="x".repeat(255),level=p.components.length;
            if(level>8||p.components.some(x=>x!==part))throw Error();
            entries=level===8?[{name:"y",kind:"file",bytes:1}]:[{name:part,kind:"directory",bytes:null}];
          }else entries=path===""?[{name:"src",kind:"directory",bytes:null},{name:"large.txt",kind:"file",bytes:1048577}]:
            path==="src"?[{name:"main.rs",kind:"file",bytes:15}]:null;
          if(!entries)throw Error();
          return {grantId:"22",...scope(),entries,excluded:path===""?2:0};
        }
        if(c==="read_project_text"){
          check(p);if(p.grantId!=="22"||p.components.join("/")!=="src/main.rs")throw Error();
          const text="<b>fixture</b>\n",value={grantId:"22",...scope(),text,bytes:new TextEncoder().encode(text).length};
          if(window.__project.stale)snap.revision++;
          if(window.__project.defer){window.__project.waiting=true;await new Promise(resolve=>{unblock=resolve});window.__project.waiting=false}
          return value;
        }
        if(c==="revoke_project_grant"){
          check(p);if(p.grantId!=="22"||Object.keys(p).length!==4)throw Error();
          grant=null;return {status:"revoked",grantId:"22",...scope()};
        }
        throw Error("unexpected native command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.locator("#project-files-summary").waitFor();
    assert.equal(await page.evaluate(()=>window.__project.calls.filter(({c})=>c.includes("project")).length),0);
    await page.locator("#project-files-summary").click();await page.locator("#project-refresh").click();
    await page.getByText("当前工作区没有项目授权。",{exact:true}).waitFor();
    await page.locator("#project-choose").click();await page.getByText("未批准选择文件夹。原授权保持不变。",{exact:true}).waitFor();
    await page.evaluate(grantRace=>{window.__project.deny=false;window.__project.deferGrant=grantRace},grantRace);await page.locator("#project-choose").click();
    if(grantRace){
      await page.waitForFunction(()=>window.__project.waiting);
      await page.evaluate(()=>{const panel=document.getElementById("project-files");panel.open=false;panel.open=true;window.__project.release()});
      await page.getByText("上次授权操作结果未确认，请读取项目状态核对，不会自动重新授权。",{exact:true}).waitFor();
      assert.equal(await page.locator("#project-choose").isVisible(),false);
      assert.equal(await page.locator("#project-browse").isVisible(),false);
      await page.locator("#project-refresh").click();
      await page.getByText("当前项目授权已核验。可手动读取文件列表。",{exact:true}).waitFor();
      assert.equal(await page.evaluate(()=>window.__project.calls.filter(({c})=>c==="choose_project_root").length),2);
    }else await page.getByText("已核验只读授权。不会自动读取文件或发送内容。",{exact:true}).waitFor();
    assert.equal(await page.evaluate(()=>window.__project.calls.filter(({c})=>c==="list_project_directory"||c==="read_project_text").length),0);
    await page.evaluate(depth=>window.__project.depth=depth,depth);
    await page.locator("#project-browse").click();await page.getByText("已跳过 2 个不允许读取的条目。",{exact:true}).waitFor();
    assert.equal(await page.evaluate(()=>document.activeElement.id),"project-location");
    if(depth){
      const part="x".repeat(255);
      for(let i=0;i<8;i++){await page.getByRole("button",{name:"打开文件夹："+part,exact:true}).click();await page.waitForFunction(i=>document.getElementById("project-location").textContent.split(" / ").length===i+2,i)}
      await page.getByText("路径超出只读访问范围",{exact:true}).waitFor();
      assert.equal(await page.getByRole("button",{name:"预览：y",exact:true}).isDisabled(),true);
      assert.equal(await page.evaluate(()=>window.__project.calls.some(({c})=>c==="read_project_text")),false);
      await page.locator("#project-root").click();await page.waitForFunction(()=>document.getElementById("project-location").textContent==="fixture-project");
      assert.equal(await page.locator("#project-root").isVisible(),false);
    }else{
      assert.equal(await page.getByRole("button",{name:"预览：large.txt",exact:true}).isDisabled(),true);
      await page.getByRole("button",{name:"打开文件夹：src",exact:true}).click();
      await page.evaluate(({stale,race})=>{window.__project.stale=stale;window.__project.defer=race},{stale,race});
      await page.getByRole("button",{name:"预览：main.rs",exact:true}).click();
      if(race){
        await page.waitForFunction(()=>window.__project.waiting);
        // Close and reopen in one JS turn, before the prior read returns.
        await page.evaluate(()=>{const panel=document.getElementById("project-files");panel.open=false;panel.open=true;window.__project.release()});
        await page.getByText("项目面板已关闭或切换。上次读取未显示，请重新读取项目授权。",{exact:true}).waitFor();
        assert.equal(await page.locator("#project-preview").isVisible(),false);
        assert.equal(await page.locator("#project-preview-body").textContent(),"");
        assert.equal(await page.evaluate(()=>window.__project.calls.filter(({c})=>c==="read_project_text").length),1);
        await page.locator("#project-refresh").click();await page.getByText("当前项目授权已核验。可手动读取文件列表。",{exact:true}).waitFor();
      }else if(stale){
        await page.getByText("项目读取未完成。请重新读取当前授权；文件可能不可访问、已变更或不是支持的文本。",{exact:true}).waitFor();
        assert.equal(await page.locator("#project-preview").isVisible(),false);assert.equal(await page.locator("#project-preview-body").textContent(),"");
        await page.locator("#project-refresh").click();await page.getByText("当前项目授权已核验。可手动读取文件列表。",{exact:true}).waitFor();
      }else{
        await page.locator("#project-preview").waitFor({state:"visible"});
        assert.equal(await page.locator("#project-preview-body").textContent(),"<b>fixture</b>\n");
        assert.equal(await page.evaluate(()=>document.activeElement.id),"project-preview-body");
        assert.equal(await page.locator("#project-preview-body b").count(),0);
        assert.equal(await page.locator("#transcript-input").inputValue(),"");
        await page.locator("#project-close-preview").click();
        assert.equal(await page.getByRole("button",{name:"预览：main.rs",exact:true}).evaluate(e=>document.activeElement===e),true);
        await page.locator("#project-root").click();await page.waitForFunction(()=>document.getElementById("project-location").textContent==="fixture-project");
        await page.getByRole("button",{name:"打开文件夹：src",exact:true}).click();
        await page.locator("#project-up").click();await page.waitForFunction(()=>document.getElementById("project-location").textContent==="fixture-project");
        await page.getByRole("button",{name:"打开文件夹：src",exact:true}).click();
        await page.evaluate(()=>window.__project.defer=true);
        await page.getByRole("button",{name:"预览：main.rs",exact:true}).focus();await page.keyboard.press("Enter");
        await page.waitForFunction(()=>window.__project.waiting);
        await page.locator("#mode-tab-settings").focus(); // move focus but do not navigate
        await page.evaluate(()=>window.__project.release());
        await page.locator("#project-preview").waitFor();
        assert.equal(await page.evaluate(()=>document.activeElement.id),"mode-tab-settings","late project result must not steal deliberate keyboard focus");
        // Closing the disclosure drops preview bytes (not simply hides them).
        await page.locator("#project-files-summary").click();
        await page.waitForFunction(()=>document.getElementById("project-preview-body").textContent==="",null,{timeout:3000});
        await page.locator("#project-files-summary").click();
      }
    }
    await page.locator("#project-revoke").click();await page.getByText("已撤销当前工作区的文件夹授权。",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-preview-body").textContent(),"");
    const writes=await page.evaluate(()=>window.__project.calls.filter(({c})=>["choose_project_root","revoke_project_grant","append_user_message","send_model_message"].includes(c)));
    assert.deepEqual(writes.map(({c})=>c),["choose_project_root","choose_project_root","revoke_project_grant"]);
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("fixture")),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH synthetic scoped read-only project PASS",width,stale,race,depth,grantRace);
  }
  // No project controls or file calls when the actual host capability is absent.
  {
    const context=await browser.newContext({viewport:{width:390,height:844}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Model-only"}],selectedWorkspaceId:"1",runs:[],capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true}};
      const calls=[];window.__noProject=calls;
      window.pixhHost={invoke:async(c,p)=>{
        calls.push(c);
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript")return {workspaceId:"1",workspaceEpoch:"7",revision:2,entries:[],nextAfterRevision:null};
        throw Error("unexpected capability command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("当前桌面版本未提供项目文件只读授权，不会尝试访问文件。",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-files").isVisible(),false);
    assert.equal(await page.evaluate(()=>window.__noProject.some(c=>c.includes("project"))),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH project capability unavailable PASS (synthetic IPC)");
  }
  // The metadata-only capability is distinct from full text-read access.
  // These synthetic replies exercise the exact four-command ABI only; no
  // real Mac/Windows picker, filesystem or product capability is asserted.
  for(const [width,downgrade] of [[1280,false],[390,false],[320,true]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(downgrade=>{
      const s={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Project"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true,projectReadOnly:downgrade,projectMetadata:!downgrade}};
      const calls=[];let grant=null;
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:5});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==5)throw Error("scope mismatch")};
      window.__metadata={calls,downgrade(){s.capabilities.projectReadOnly=false;s.capabilities.projectMetadata=true}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_project_grant"){check(p);return grant&&{...grant,...scope()}}
        if(c==="choose_project_root"){check(p);if(Object.keys(p).length!==3)throw Error();grant={grantId:"22",displayName:"metadata-project"};return {status:"granted",...grant,...scope()}}
        if(c==="list_project_directory"){
          check(p);if(!grant||p.grantId!=="22"||Object.keys(p).length!==5)throw Error();
          return {grantId:"22",...scope(),entries:p.components.length?[{name:"inside.txt",kind:"file",bytes:6}]:[{name:"src",kind:"directory",bytes:null},{name:"README.md",kind:"file",bytes:12}],excluded:0};
        }
        if(c==="read_project_text"&&s.capabilities.projectReadOnly===true){
          check(p);if(!grant||p.grantId!=="22"||p.components.join("/")!=="README.md")throw Error();
          return {grantId:"22",...scope(),text:"old preview",bytes:11};
        }
        if(c==="revoke_project_grant"){check(p);if(!grant||p.grantId!=="22")throw Error();grant=null;return {status:"revoked",grantId:"22",...scope()}}
        throw Error("unexpected command");
      }};
    },downgrade);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.locator("#project-files-summary").waitFor();
    assert.equal(await page.locator('[data-mode-badge="native-chat"]').textContent(),downgrade?"受控只读项目":"仅目录信息");
    const metadataStatus=page.locator("#capability-status-list .status-kv-row").filter({hasText:"项目目录信息（不读取内容）"}).locator("dd");
    assert.equal(await metadataStatus.textContent(),downgrade?"未提供":"支持 · 需授权");
    assert.equal(await page.evaluate(()=>window.__metadata.calls.some(({c})=>c.includes("project"))),false);
    await page.locator("#mode-tab-project").click();
    assert.equal(await page.locator("#project-files").evaluate(e=>e.open),true);
    assert.equal(await page.evaluate(()=>window.__metadata.calls.some(({c})=>c.includes("project"))),false);
    await page.locator("#project-refresh").click();
    await page.getByText("当前工作区没有项目授权。",{exact:true}).waitFor();await page.locator("#project-choose").click();
    await page.getByText(downgrade?"已核验只读授权。不会自动读取文件或发送内容。":"已核验目录信息授权。不会读取或发送文件内容。",{exact:true}).waitFor();
    await page.locator("#project-browse").click();
    if(downgrade){
      await page.getByRole("button",{name:"预览：README.md",exact:true}).click();
      await page.getByText("old preview",{exact:true}).waitFor();
      await page.evaluate(()=>window.__metadata.downgrade());
      await page.locator("#transcript-refresh").click();
      await page.getByText("项目文件（仅目录信息）",{exact:true}).waitFor();
      assert.equal(await page.locator('[data-mode-badge="native-chat"]').textContent(),"仅目录信息");
      assert.equal(await metadataStatus.textContent(),"支持 · 需授权");
      assert.equal(await page.locator("#project-preview-body").textContent(),"");
      assert.equal(await page.locator("#project-files").evaluate(e=>e.open),false);
      await page.locator("#project-files-summary").click();await page.locator("#project-refresh").click();
      await page.getByText("当前目录信息授权已核验。可手动读取目录信息。",{exact:true}).waitFor();
      await page.locator("#project-browse").click();
    }
    await page.getByText("README.md",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-files-summary").textContent(),"项目文件（仅目录信息）");
    assert.equal(await page.getByRole("button",{name:"预览：README.md",exact:true}).count(),0);
    assert.equal(await page.locator("#project-preview").isVisible(),false);
    await page.getByRole("button",{name:"打开文件夹：src",exact:true}).click();
    await page.getByText("inside.txt",{exact:true}).waitFor();
    assert.equal(await page.getByRole("button",{name:"预览：inside.txt",exact:true}).count(),0);
    await page.locator("#project-root").click();await page.getByText("README.md",{exact:true}).waitFor();
    await page.locator("#project-revoke").click();await page.getByText("已撤销当前工作区的文件夹授权。",{exact:true}).waitFor();
    const commands=await page.evaluate(()=>window.__metadata.calls.filter(({c})=>c.includes("project")||c==="send_model_message"||c==="append_user_message").map(({c})=>c));
    assert.deepEqual(commands,downgrade?
      ["get_project_grant","choose_project_root","get_project_grant","list_project_directory","read_project_text","get_project_grant","list_project_directory","list_project_directory","list_project_directory","revoke_project_grant","get_project_grant"]:
      ["get_project_grant","choose_project_root","get_project_grant","list_project_directory","list_project_directory","list_project_directory","revoke_project_grant","get_project_grant"]);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH explicit project metadata-only UI PASS (synthetic IPC)",width,downgrade);
  }
  // Same revision can have a different actual project access mode. A
  // full-read preview pending during a move to the Windows owned-area
  // capability must not cross the mode boundary or preserve a grant. This
  // synthetic bridge does not assert a real Windows picker or filesystem.
  for(const width of [1280,390,320]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:5,workspaces:[{id:"1",workspaceEpoch:"7",title:"Project"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true,projectReadOnly:true}};
      let kind="text",grant=null,release=null;const calls=[];
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:5});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==5)throw Error("wrong scope")};
      const grantFor=()=>({grantId:{"text":"22","owned-area":"23","metadata":"24"}[kind],displayName:{"text":"full-project","owned-area":"owned-project","metadata":"metadata-project"}[kind]});
      const setMode=next=>{
        kind=next;grant=null;delete s.capabilities.projectReadOnly;delete s.capabilities.projectOwnedArea;delete s.capabilities.projectMetadata;
        if(kind==="metadata")s.capabilities.projectMetadata=true;
        else{s.capabilities.projectReadOnly=true;if(kind==="owned-area")s.capabilities.projectOwnedArea=true;}
      };
      window.__owned={calls,setMode,waiting:()=>!!release,release:()=>{const callback=release;release=null;callback()}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="read_transcript"){check(p);return {...scope(),entries:[],nextAfterRevision:null}}
        if(c==="get_project_grant"){check(p);return grant&&{...grant,...scope()}}
        if(c==="choose_project_root"){check(p);if(Object.keys(p).length!==3)throw Error("invalid chooser");grant=grantFor();return {status:"granted",...grant,...scope()}}
        if(c==="list_project_directory"){check(p);if(!grant||p.grantId!==grant.grantId||Object.keys(p).length!==5)throw Error("invalid list");
          return {grantId:grant.grantId,...scope(),entries:[{name:"README.md",kind:"file",bytes:12}],excluded:0}}
        if(c==="read_project_text"){
          check(p);if(kind==="metadata"||!grant||p.grantId!==grant.grantId||p.components.join("/")!=="README.md")throw Error("invalid text");
          const prior={grantId:grant.grantId,...scope(),text:kind==="text"?"stale secret preview":"owned fixture preview",bytes:kind==="text"?20:21};
          if(kind==="text")await new Promise(resolve=>release=resolve);
          return prior;
        }
        if(c==="revoke_project_grant"){check(p);if(!grant||p.grantId!==grant.grantId)throw Error("invalid revoke");const prior=grant;grant=null;return {status:"revoked",grantId:prior.grantId,...scope()}}
        throw Error("unexpected command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.locator("#project-files-summary").waitFor();
    await page.locator("#project-files-summary").click();await page.locator("#project-refresh").click();
    await page.locator("#project-choose").click();await page.getByText("已核验只读授权。不会自动读取文件或发送内容。",{exact:true}).waitFor();
    await page.locator("#project-browse").click();await page.getByRole("button",{name:"预览：README.md",exact:true}).click();
    await page.waitForFunction(()=>window.__owned.waiting());
    await page.evaluate(()=>{window.__owned.setMode("owned-area");window.__owned.release()});
    await page.getByText("项目文件（已有私有项目 · 只读）",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-files").evaluate(e=>e.open),false);
    assert.equal(await page.locator("#project-preview-body").textContent(),"");
    assert.equal(await page.getByText("stale secret preview",{exact:true}).count(),0);
    assert.equal(await page.locator('[data-mode-badge="native-chat"]').textContent(),"私有项目只读");
    await page.locator("#project-files-summary").click();
    await page.getByText("仅在当前原生工作区，允许从 Pixh 应用私有项目目录中选择一个已有的直接子文件夹。不支持任意本机文件夹，不会自动创建文件夹、更改权限、读取或上传，重启后需重新授权。",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-choose").isHidden(),true);
    await page.locator("#project-refresh").click();
    await page.getByRole("button",{name:"选择已有私有项目文件夹",exact:true}).click();
    await page.getByText("已核验已有私有项目只读授权。不会自动读取文件或发送内容。",{exact:true}).waitFor();
    await page.locator("#project-browse").click();
    await page.getByRole("button",{name:"预览：README.md",exact:true}).click();
    await page.getByText("owned fixture preview",{exact:true}).waitFor();
    await page.locator("#project-revoke").click();await page.getByText("已撤销当前工作区的文件夹授权。",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-preview-body").textContent(),"");
    await page.getByRole("button",{name:"选择已有私有项目文件夹",exact:true}).click();
    await page.getByText("已核验已有私有项目只读授权。不会自动读取文件或发送内容。",{exact:true}).waitFor();
    await page.locator("#project-browse").click();await page.getByRole("button",{name:"预览：README.md",exact:true}).click();
    await page.getByText("owned fixture preview",{exact:true}).waitFor();
    await page.evaluate(()=>window.__owned.setMode("metadata"));
    await page.locator("#transcript-refresh").click();await page.getByText("项目文件（仅目录信息）",{exact:true}).waitFor();
    assert.equal(await page.locator("#project-files").evaluate(e=>e.open),false);
    assert.equal(await page.locator("#project-preview-body").textContent(),"");
    await page.locator("#project-files-summary").click();await page.locator("#project-refresh").click();await page.locator("#project-choose").click();
    await page.getByText("已核验目录信息授权。不会读取或发送文件内容。",{exact:true}).waitFor();
    await page.locator("#project-browse").click();await page.getByText("README.md",{exact:true}).waitFor();
    assert.equal(await page.getByRole("button",{name:"预览：README.md",exact:true}).count(),0);
    await page.locator("#project-revoke").click();await page.getByText("已撤销当前工作区的文件夹授权。",{exact:true}).waitFor();
    const calls=await page.evaluate(()=>window.__owned.calls);
    assert.deepEqual(calls.filter(({c})=>c==="read_project_text").map(({p})=>p.grantId),["22","23","23"]);
    assert.deepEqual(calls.filter(({c})=>c==="revoke_project_grant").map(({p})=>p.grantId),["23","24"]);
    assert.equal(calls.filter(({c})=>c==="choose_project_root").length,4);
    assert.equal(calls.some(({p})=>p&&Object.keys(p).some(k=>["rootPath","path","approved","create"].includes(k))),false);
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("owned-project")),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);
    await context.close();console.log("PIXH owned-area capability migration PASS (synthetic IPC)",width);
  }
  // Generic sidebar and palette entry must load only the actual selected
  // native workspace when its current transcript is absent or outdated.
  for(const [width,mode] of [[1280,"sidebar"],[390,"palette-deferred"],[320,"scope-drift"]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(()=>{
      const s={schema:1,revision:200,workspaces:[{id:"1",workspaceEpoch:"7",title:"First audit workspace"},{id:"2",workspaceEpoch:"8",title:"Second audit workspace"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:false,workspaces:true,transcript:true,modelSetup:true,transcriptWindow:true}};
      const rows=Array.from({length:101},(_,i)=>({id:String(i+3),revision:i+3,role:"user",replyTo:null,text:"Second workspace history "+(i+1)}));
      const calls=[];let unblock;
      window.__chatEntry={calls,defer:false,drift:false,release(){if(!unblock)throw Error("no deferred selection");unblock();unblock=null}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot"){
          if(window.__chatEntry.drift){window.__chatEntry.drift=false;s.selectedWorkspaceId="1";s.revision++}
          return structuredClone(s);
        }
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,catalogRevision:3,profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"}],activeProfileId:"10",activeProfileRevision:3};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="select_workspace"){
          if(p.expectedRevision!==s.revision||!s.workspaces.some(w=>w.id===p.workspaceId&&w.workspaceEpoch===p.workspaceEpoch))throw Error("wrong selection");
          if(window.__chatEntry.defer){window.__chatEntry.defer=false;await new Promise(resolve=>{unblock=resolve})}
          s.selectedWorkspaceId=p.workspaceId;s.revision++;return {};
        }
        if(c==="read_transcript_window"){
          const w=s.workspaces.find(w=>w.id===s.selectedWorkspaceId);
          if(p.workspaceId!==w.id||p.workspaceEpoch!==w.workspaceEpoch||p.expectedRevision!==s.revision||p.limit!==100)throw Error("wrong entry scope");
          const all=w.id==="2"?rows:[],end=p.beforeRevision===null?all.length:all.findIndex(e=>e.revision===p.beforeRevision);
          if(end<0)throw Error("wrong cursor");
          const start=Math.max(0,end-100),entries=all.slice(start,end),tail=all.at(-1);
          return {workspaceId:w.id,workspaceEpoch:w.workspaceEpoch,revision:s.revision,entries,previousBeforeRevision:start?entries[0].revision:null,tail:tail?{id:tail.id,revision:tail.revision}:null,priorUserRefs:[]};
        }
        if(c==="read_model_run_status")return null;
        throw Error("unexpected command");
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>new URL(route.request().url()).origin===origin?route.continue():(foreign.push("unexpected-origin"),route.abort()));
    const mobile=width<=720,nav=async name=>{if(mobile)await page.locator("#open-nav").click();await page.locator('[data-view="'+name+'"]').click()};
    const entry=async()=>{if(mode==="palette-deferred"){
      await page.locator("#command-palette-open").click();
      const query=page.locator("#command-query");await query.fill("工作区对话");await query.press("Enter");
    }else await nav("native-chat")};
    const windows=()=>page.evaluate(()=>window.__chatEntry.calls.filter(x=>x.c==="read_transcript_window").map(x=>x.p));
    const choose=async id=>{await nav("team");await page.locator("#native-workspace-choice").selectOption(id);await page.locator('[data-native-action="workspace-select"]').click()};
    await page.goto(origin);
    await page.waitForFunction(()=>!document.getElementById("transcript-input").disabled);
    assert.equal((await windows()).length,1);
    await page.locator("#transcript-input").fill("Unsent first workspace draft");
    if(mode==="palette-deferred")await page.evaluate(()=>window.__chatEntry.defer=true);
    await choose("2");
    if(mode==="palette-deferred"){
      await page.waitForFunction(()=>window.__chatEntry.calls.some(x=>x.c==="select_workspace"&&x.p.workspaceId==="2"));
      await entry();await page.locator("#native-chat").waitFor({state:"visible"});
      assert.equal((await windows()).length,1);
      await page.evaluate(()=>window.__chatEntry.release());
    }else{
      await page.getByText("当前工作区：Second audit workspace · #2",{exact:true}).waitFor();
      if(mode==="scope-drift")await page.evaluate(()=>window.__chatEntry.drift=true);
      await entry();
    }
    if(mode==="scope-drift"){
      await page.getByText("原生状态未确认，请读取原生记录。",{exact:true}).waitFor();
      assert.equal(await page.locator("#model-send").isDisabled(),true);
      assert.equal((await windows()).length,1);
      await page.locator("#transcript-refresh").click();
      await page.waitForFunction(()=>!document.getElementById("transcript-input").disabled);
      assert.equal(await page.locator("#transcript-input").inputValue(),"Unsent first workspace draft");
      assert.equal((await windows()).length,2);
      assert.equal((await windows()).at(-1).workspaceId,"1");
    }else{
      await page.getByText("原生记录已核验。发送模型需原生确认。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-entries article").count(),100);
      assert.equal(await page.locator("#transcript-input").isEnabled(),true);
      assert.equal(await page.locator("#model-send").isEnabled(),false); // no text to send
      let read=await windows();assert.equal(read.length,2);
      assert.deepEqual(read.at(-1),{workspaceId:"2",workspaceEpoch:"8",expectedRevision:201,beforeRevision:null,limit:100});
      await page.locator("#transcript-input").fill("Unsent second workspace draft");
      await page.locator("#transcript-more").click();
      await page.getByText("正在查看较早记录；返回最新记录后可继续对话，草稿保留。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-entries article").count(),1);
      const oldPage=await windows();assert.equal(oldPage.length,3);
      await nav("team");await entry();
      await page.getByText("正在查看较早记录；返回最新记录后可继续对话，草稿保留。",{exact:true}).waitFor();
      assert.deepEqual(await windows(),oldPage);
      assert.equal(await page.locator("#transcript-input").inputValue(),"Unsent second workspace draft");
      await page.locator("#transcript-latest").click();
      await page.getByText("原生记录已核验。发送模型需原生确认。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-input").inputValue(),"Unsent second workspace draft");
      await choose("1");await page.getByText("当前工作区：First audit workspace · #1",{exact:true}).waitFor();
      await entry();await page.waitForFunction(()=>!document.getElementById("transcript-input").disabled);
      assert.equal(await page.locator("#transcript-input").inputValue(),"Unsent first workspace draft");
      read=await windows();assert.equal(read.length,5);assert.equal(read.at(-1).workspaceId,"1");
    }
    const mutations=await page.evaluate(()=>window.__chatEntry.calls.filter(x=>["select_workspace","append_user_message","send_model_message","queue_run"].includes(x.c)).map(x=>x.c));
    assert.deepEqual(mutations,mode==="scope-drift"?["select_workspace"]:["select_workspace","select_workspace"]);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH bounded native chat page entry PASS",width,mode);
  }
  // Genuine bounded renderer windows against a synthetic native projection
  // with >10k real fixture rows. No provider/network or actual native call.
  for(const [width,stale] of [[1280,false],[390,false],[320,true]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(()=>{
      const snap={schema:1,revision:10020,workspaces:[{id:"1",workspaceEpoch:"7",title:"Long history"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:false,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,transcriptWindow:true}};
      const rows=Array.from({length:10003},(_,i)=>{const n=i+3;return {id:String(n),revision:n,role:n===10004?"assistant":"user",replyTo:n===10004?"3":null,text:"Fixture history "+n}});
      const calls=[];let run=null;
      window.__tail={calls,stale:false,finish(){
        if(!run||run.phase!=="dispatch-uncertain")throw Error("no admitted run");
        snap.revision++;const id=String(snap.revision);
        rows.push({id,revision:snap.revision,role:"assistant",replyTo:run.userMessageId,text:"Actual fixture tail reply"});
        run={...run,revision:snap.revision,phase:"closed",resultMessageId:id};snap.runs[0].phase="closed";
      }};
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:snap.revision});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==snap.revision)throw Error("wrong scope/revision")};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(snap);
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,
          profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"}],activeProfileId:"10",activeProfileRevision:3};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript_window"){
          check(p);if(p.limit!==100||Object.keys(p).length!==5)throw Error("bad window");
          const end=p.beforeRevision===null?rows.length:rows.findIndex(e=>e.revision===p.beforeRevision);
          if(end<0)throw Error("missing cursor");
          const start=Math.max(0,end-100),entries=rows.slice(start,end),ids=new Set(entries.map(e=>e.id));
          const refs=entries.filter(e=>e.replyTo&&!ids.has(e.replyTo)).map(e=>{const r=rows.find(x=>x.id===e.replyTo);return {id:r.id,revision:r.revision}});
          const {id,revision}=rows.at(-1),value={...scope(),entries,previousBeforeRevision:start?entries[0].revision:null,tail:{id,revision},priorUserRefs:refs};
          if(window.__tail.stale&&p.beforeRevision!==null)value.revision++;
          return structuredClone(value);
        }
        if(c==="read_model_run_status"){
          check(p);return run&&run.userMessageId===p.userMessageId?{...run,revision:snap.revision,
            ...(run.phase==="dispatch-uncertain"?{preview:"<b>Provisional only</b> 你好"}:{})}:null;
        }
        if(c==="preview_purge_settings"){
          if(p.text!=="Fixture sample"||p.settings.enabled!==false||Object.keys(p).length!==2)throw Error("wrong governance preview");
          return {text:p.text,rewrites:0,presetInjected:false};
        }
        if(c==="append_user_message"){
          check(p);const expected=run?.phase==="closed"?"Saved note after verified reply":"Continue from verified newest window";
          if(p.text!==expected)throw Error("wrong draft");
          snap.revision++;const id=String(snap.revision);
          rows.push({id,revision:snap.revision,role:"user",replyTo:null,text:p.text});
          return {...scope(),messageId:id};
        }
        if(c==="send_model_message"){
          check(p);if(p.userMessageId!==rows.at(-1).id||p.profileId!=="10"||p.profileRevision!==3||run)throw Error("wrong model binding");
          snap.revision++;run={...scope(),userMessageId:p.userMessageId,runId:"20000",phase:"dispatch-uncertain",cancelRequested:false,termination:null,resultMessageId:null,profileId:"10",profileRevision:3};
          snap.runs=[{id:"20000",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"}];
          return {status:"admitted",runId:run.runId,userMessageId:run.userMessageId,revision:snap.revision};
        }
        throw Error("unexpected command "+c);
      }};
    });
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生记录已核验。发送模型需原生确认。",{exact:true}).waitFor();
    assert.equal(await page.locator("#transcript-entries article").count(),100);
    assert.equal(await page.locator("#transcript-input").isEnabled(),true);
    assert.equal(await page.locator("#transcript-entries").getByText("Fixture history 3",{exact:true}).count(),0);
    await page.locator("#transcript-input").fill("Continue from verified newest window");
    await page.evaluate(stale=>window.__tail.stale=stale,stale);
    await page.locator("#transcript-more").click();
    if(stale){
      await page.getByText("原生状态未确认，请读取原生记录。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-input").isDisabled(),true);
      await page.locator("#transcript-refresh").click();
    }else{
      await page.getByText("正在查看较早记录；返回最新记录后可继续对话，草稿保留。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-input").isDisabled(),true);
      assert.equal(await page.locator("#transcript-entries article").count(),100);
      await page.locator("#transcript-latest").click();
    }
    await page.getByText("原生记录已核验。发送模型需原生确认。",{exact:true}).waitFor();
    assert.equal(await page.locator("#transcript-input").inputValue(),"Continue from verified newest window");
    await page.locator("#model-send").click();await page.getByText("已提交模型，等待真实回复…",{exact:true}).waitFor();
    await page.locator("#live-reply").waitFor({state:"visible"});
    assert.equal(await page.locator("#live-text").textContent(),"<b>Provisional only</b> 你好");
    assert.equal(await page.locator("#live-text b").count(),0);
    assert.equal(await page.locator("#transcript-entries").getByText("<b>Provisional only</b> 你好",{exact:true}).count(),0);
    await page.evaluate(()=>window.__tail.finish());
    await page.getByText("已核验原生模型回复。",{exact:true}).waitFor();
    assert.equal(await page.locator("#live-reply").isHidden(),true);
    assert.equal(await page.locator("#live-text").textContent(),"");
    assert.equal(await page.locator("#transcript-entries article").last().evaluate(e=>e.firstChild.textContent),"Actual fixture tail reply");
    assert.equal(await page.locator("#transcript-entries article").count(),100);
    assert.equal(await page.locator("#transcript-input").inputValue(),"");
    // A later saved-only user row is not the previous verified reply.
    await page.locator("#transcript-input").fill("Saved note after verified reply");
    await page.locator("#transcript-save").click();
    await page.locator("#model-status").getByText("当前模型：fixture-model · 发送前需要原生确认。",{exact:true}).waitFor();
    assert.equal(await page.locator("#transcript-input").inputValue(),"");
    const latestRows=page.locator("#transcript-entries article");
    assert.equal(await latestRows.count(),100);
    assert.equal(await latestRows.last().evaluate(e=>e.firstChild.textContent),"Saved note after verified reply");
    assert.equal(await latestRows.nth(98).evaluate(e=>e.firstChild.textContent),"Actual fixture tail reply");
    assert.equal(await page.locator("#live-reply").isHidden(),true);
    await page.locator("#model-open-settings").click();
    assert.equal(await page.locator("#settings-providers").getAttribute("aria-pressed"),"true");
    assert.equal(await page.locator("#provider-controls").isVisible(),true);
    await page.locator('[data-settings-filter="purge"]').click();
    await page.locator("#purge-preview-section > summary").click();
    await page.locator("#purge-sample").fill("Fixture sample");
    await page.locator("#purge-preview").click();
    await page.locator("#purge-preview-output").waitFor({state:"visible"});
    assert.equal(await page.locator("#purge-result").inputValue(),"Fixture sample");
    await page.locator("#purge-clear").click();
    assert.equal(await page.locator("#purge-result").inputValue(),"");
    assert.equal(await page.locator("#purge-preview-output").isHidden(),true);
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("Fixture sample")||JSON.stringify(localStorage).includes("Provisional only")),false);
    const calls=await page.evaluate(()=>window.__tail.calls);
    assert.deepEqual(calls.filter(({c})=>["append_user_message","send_model_message"].includes(c)).map(({c})=>c),["append_user_message","send_model_message","append_user_message"]);
    assert.equal(calls.filter(({c})=>c==="preview_purge_settings").length,1);
    assert.equal(calls.some(({c})=>c==="set_purge_settings"),false);
    assert.equal(calls.some(({c})=>c==="read_transcript"),false);
    assert.equal(calls.filter(({c,p})=>c==="read_transcript_window"&&p.beforeRevision!==null).length,1);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH synthetic bounded native transcript window PASS",width,stale);
  }
  // A saved-only native record can be deliberately sent by its original
  // user ID, only after exact fresh tail and null-binding readback. Synthetic
  // IPC here proves the UI command sequence; no provider/OS-dialog claim.
  for(const [width,windowed,refuse] of [[1280,false,false],[390,true,false],[320,true,true]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(windowed=>{
      const s={schema:1,revision:2,workspaces:[{id:"1",workspaceEpoch:"7",title:"Saved message"}],selectedWorkspaceId:"1",runs:[],
        capabilities:{runtime:true,teams:false,transcript:true,modelSetup:true,...(windowed?{transcriptWindow:true}:{})}};
      const rows=[],calls=[];let run=null;
      const scope=()=>({workspaceId:"1",workspaceEpoch:"7",revision:s.revision});
      const check=p=>{if(p.workspaceId!=="1"||p.workspaceEpoch!=="7"||p.expectedRevision!==s.revision)throw Error("scope mismatch")};
      window.__saved={calls,refuse:false,finish(){
        if(!run||run.phase!=="dispatch-uncertain")throw Error();
        ++s.revision;const id=String(s.revision);
        rows.push({id,revision:s.revision,role:"assistant",replyTo:run.userMessageId,text:"Actual saved-row fixture reply"});
        run={...run,...scope(),phase:"closed",resultMessageId:id};s.runs[0].phase="closed";s.runs[0].resultState="unreviewed";
      }};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:true,transcriptBody:true,catalogRevision:3,
          profiles:[{id:"10",revision:3,model:"fixture-model",mode:"anonymous",state:"enabled",credentialStatus:"anonymous"}],activeProfileId:"10",activeProfileRevision:3};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="read_transcript"){check(p);return {...scope(),entries:rows.filter(e=>e.revision>p.afterRevision).slice(0,p.limit),nextAfterRevision:null}}
        if(c==="read_transcript_window"){check(p);if(p.beforeRevision!==null)throw Error();const last=rows.at(-1);
          return {...scope(),entries:structuredClone(rows),previousBeforeRevision:null,tail:last?{id:last.id,revision:last.revision}:null,priorUserRefs:[]}}
        if(c==="append_user_message"){
          check(p);if(rows.length||p.text!=="Saved row for explicit send")throw Error("duplicate save");
          ++s.revision;rows.push({id:"3",revision:s.revision,role:"user",replyTo:null,text:p.text});
          return {...scope(),messageId:"3"};
        }
        if(c==="read_model_run_status"){check(p);if(p.userMessageId!=="3"||window.__saved.refuse)throw Error("binding unknown");return run?{...run,...scope()}:null}
        if(c==="send_model_message"){
          check(p);if(p.userMessageId!=="3"||p.profileId!=="10"||p.profileRevision!==3||run||Object.hasOwn(p,"text"))throw Error();
          ++s.revision;run={...scope(),userMessageId:"3",runId:"20",phase:"dispatch-uncertain",cancelRequested:false,termination:null,resultMessageId:null,profileId:"10",profileRevision:3};
          s.runs=[{id:"20",workspaceId:"1",workspaceEpoch:"7",phase:"dispatch-uncertain",cancelRequested:false,resultState:"none"}];
          return {status:"admitted",revision:s.revision,runId:"20",userMessageId:"3"};
        }
        throw Error("unexpected command");
      }};
    },windowed);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.locator("#transcript-input").fill("Saved row for explicit send");await page.locator("#transcript-save").click();
    const saved=page.locator("#model-send-saved");await saved.waitFor();
    assert.match(await saved.textContent(),/#3/);
    assert.equal(await page.evaluate(()=>window.__saved.calls.filter(({c})=>c==="send_model_message").length),0);
    if(refuse)await page.evaluate(()=>window.__saved.refuse=true);
    await saved.click();
    if(refuse){
      await page.getByText("已保存消息尚未核验，本次未发送。请重新读取当前记录与模型配置。",{exact:true}).waitFor();
      assert.equal(await saved.isVisible(),false);
      assert.equal(await page.locator("#transcript-entries article").count(),1);
    }else{
      await page.getByText("已提交模型，等待真实回复…",{exact:true}).waitFor();
      assert.equal(await saved.isVisible(),false);
      await page.evaluate(()=>window.__saved.finish());
      await page.getByText("已核验原生模型回复。",{exact:true}).waitFor();
      assert.equal(await page.locator("#transcript-entries article").count(),2);
      assert.equal(await page.locator("#transcript-entries article").last().evaluate(e=>e.firstChild.textContent),"Actual saved-row fixture reply");
    }
    const calls=await page.evaluate(()=>window.__saved.calls);
    assert.deepEqual(calls.filter(({c})=>["append_user_message","send_model_message"].includes(c)).map(({c})=>c),refuse?["append_user_message"]:["append_user_message","send_model_message"]);
    if(!refuse){const index=calls.findIndex(({c})=>c==="send_model_message");assert.ok(calls.slice(0,index).some(({c,p})=>c==="read_model_run_status"&&p.userMessageId==="3"))}
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH explicit saved-row send PASS (synthetic IPC)",width,refuse);
  }
  // Local Markdown rendering, inline edit/delete with focus restoration,
  // task status filtering, scroll-to-bottom, and palette theme toggle.
  for (const width of [1280, 320]) {
    const context = await browser.newContext({viewport: {width, height: 640}});
    const page = await context.newPage();
    const errs = [], foreign = [];
    page.on("pageerror", () => errs.push("page-error"));
    await page.route("**/*", route => {
      if (new URL(route.request().url()).origin !== origin) {
        foreign.push("unexpected-origin");
        return route.abort();
      }
      return route.continue();
    });
    await page.goto(origin);
    const prompt = page.locator("#prompt");
    // 1. Plain-text message keeps article.firstChild Text node.
    await prompt.fill("纯文本笔记");
    await prompt.press("Enter");
    assert.equal(await page.locator("#messages article").first().evaluate(el => el.firstChild.nodeType), 3);
    // 2. Bounded Markdown rendering + in-conversation find inside rendered Markdown.
    await prompt.fill("- 列表要点\n> 引用文字\n```js\nconst answer = 42;\n```");
    await prompt.press("Enter");
    const mdArticle = page.locator("#messages article").nth(1);
    assert.equal(await mdArticle.locator(".markdown-body ul li").textContent(), "列表要点");
    assert.equal(await mdArticle.locator(".markdown-body blockquote").textContent(), "引用文字");
    assert.equal(await mdArticle.locator(".markdown-code-bar button").textContent(), "复制代码");
    await page.locator("#find-toggle").click();
    await page.locator("#find-query").fill("列表要点");
    assert.equal(await page.locator("#find-count").textContent(), "1 / 1");
    await page.locator("#find-close").click();
    // 3. Inline edit: Escape cancels, QuotaExceededError keeps editor open, Ctrl+Enter saves & persists.
    await page.getByRole("button", {name: "编辑第 1 条消息"}).click();
    const editor = page.locator("#messages .message-editor textarea");
    await editor.fill("放弃修改");
    await editor.press("Escape");
    assert.equal(await page.locator("#messages article").first().evaluate(el => el.firstChild.nodeValue), "纯文本笔记");
    assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")), "编辑第 1 条消息");
    await page.getByRole("button", {name: "编辑第 1 条消息"}).click();
    await editor.fill("已编辑笔记");
    await page.evaluate(() => {
      const orig = Storage.prototype.setItem;
      Storage.prototype.setItem = function () {
        Storage.prototype.setItem = orig;
        throw new DOMException("fixture", "QuotaExceededError");
      };
    });
    await editor.press("Control+Enter");
    assert.equal(await editor.isVisible(), true);
    assert.equal(await editor.inputValue(), "已编辑笔记");
    await editor.press("Control+Enter");
    assert.equal(await page.locator("#messages article").first().evaluate(el => el.firstChild.nodeValue), "已编辑笔记");
    assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")), "编辑第 1 条消息");
    await page.reload();
    assert.equal(await page.locator("#messages article").first().evaluate(el => el.firstChild.nodeValue), "已编辑笔记");
    // 4. Delete local note restores focus.
    await page.getByRole("button", {name: "删除第 1 条消息"}).click();
    assert.equal(await page.locator("#messages article").count(), 1);
    assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")), "删除第 1 条消息");
    // 5. Scroll-to-bottom button appears when scrolled up in tall local conversation and jumps down.
    const filler = Array.from({length: 30}, (_, i) => "第 " + (i + 1) + " 行测试内容").join("\n");
    for (let i = 0; i < 4; i++) {
      await prompt.fill(filler);
      await prompt.press("Enter");
    }
    const messages = page.locator("#messages");
    await messages.evaluate(el => { el.scrollTop = 0; el.dispatchEvent(new Event("scroll")); });
    const scrollBtn = page.locator("#chat-scroll-bottom");
    await scrollBtn.waitFor({state: "visible"});
    await scrollBtn.click();
    assert.equal(await scrollBtn.isHidden(), true);
    assert.equal(await messages.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight <= 2), true);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    // 6. Palette quick action toggles dark mode without overflowing.
    const beforeTheme = await page.locator("html").getAttribute("data-appearance");
    await page.locator("#command-palette-open").click();
    await page.locator("#command-query").fill("外观");
    await page.locator("#command-query").press("Enter");
    const afterTheme = await page.locator("html").getAttribute("data-appearance");
    assert.notEqual(afterTheme, beforeTheme);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    // 7. Task status filter pills with live counts, auto-reset on create and palette jump.
    if (width <= 720) await page.locator("#open-nav").click();
    await page.getByRole("button", {name: "团队任务", exact: true}).click();
    await page.locator("#task-filters").waitFor({state: "hidden"});
    await page.locator("#task-title").fill("待办事项");
    await page.getByRole("button", {name: "创建任务"}).click();
    await page.locator("#task-title").fill("进行中事项");
    await page.getByRole("button", {name: "创建任务"}).click();
    await page.getByRole("combobox", {name: "任务状态：进行中事项 · 未分配"}).selectOption("doing");
    const filters = page.locator("#task-filters");
    await filters.waitFor({state: "visible"});
    assert.equal(await filters.getByRole("button", {name: "全部 (2)"}).getAttribute("aria-pressed"), "true");
    await filters.getByRole("button", {name: "待办 (1)"}).click();
    assert.equal(await page.locator("#task-list article.task").count(), 1);
    await filters.getByRole("button", {name: "已完成 (0)"}).click();
    assert.equal(await page.locator("#task-list article.task").count(), 0);
    await page.getByText("当前筛选下暂无任务", {exact: true}).waitFor();
    // Creating a new task while filtered to 已完成 resets filter to 全部.
    await page.locator("#task-title").fill("新建可见");
    await page.getByRole("button", {name: "创建任务"}).click();
    assert.equal(await filters.getByRole("button", {name: "全部 (3)"}).getAttribute("aria-pressed"), "true");
    assert.equal(await page.locator("#task-list article.task").count(), 3);
    // Command palette jump to a filtered-out task resets filter to 全部 and focuses its select.
    await filters.getByRole("button", {name: "待办 (2)"}).click();
    await page.locator("#command-palette-open").click();
    await page.locator("#command-query").fill("进行中事项");
    await page.locator("#command-query").press("Enter");
    assert.equal(await filters.getByRole("button", {name: "全部 (3)"}).getAttribute("aria-pressed"), "true");
    assert.equal(await page.getByRole("combobox", {name: "任务状态：进行中事项 · 未分配"}).evaluate(e => document.activeElement === e), true);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    assert.deepEqual(errs, []);
    assert.deepEqual(foreign, []);
    await context.close();
    console.log("PIXH local Markdown, note edit/delete, task filters, scroll-to-bottom & palette action PASS", width);
  }
  // Provider quick-setup presets & built-in Purge governance templates (synthetic IPC).
  for (const [width, localEnabled] of [[1280, false], [320, true]]) {
    const context = await browser.newContext({viewport: {width, height: 760}});
    await context.addInitScript((localEnabled) => {
      const snap = {
        schema: 1, revision: 2,
        workspaces: [{id: "1", workspaceEpoch: "7", title: "Preset workspace"}],
        selectedWorkspaceId: "1", runs: [],
        capabilities: {
          runtime: true, teams: false, transcript: true,
          modelSetup: true, modelDisconnect: true, modelLocalTransport: localEnabled, modelListing: localEnabled, piSession: localEnabled,
        },
      };
      const data = {
        runtimeEnabled: true, transcriptBody: true, sessionUncertain: false,
        catalogRevision: 1, activeProfileId: null, activeProfileRevision: null,
        profiles: [{id:"9",revision:1,model:"saved-model",mode:"bearer-required",state:"enabled",credentialStatus:"missing",
          ...(localEnabled?{transport:"public-https"}:{})}],
      };
      const calls = [];
      window.__presetFixture = {calls, pi: {
        revision:"a".repeat(64), provider:"fixture", model:"demo",
        tools:["read"], busy:false, pending:false, rows:[{label:"pi",text:"<img src=x>"}], partial:"",
      }};
      window.pixhHost = {
        invoke: async (c, p) => {
          calls.push({c, p: structuredClone(p)});
          if (c === "pi_session_request") {
            if (p.action==="read") return structuredClone(window.__presetFixture.pi);
            return {accepted:true};
          }
          if (c === "get_snapshot") return structuredClone(snap);
          if (c === "get_provider_profiles") return structuredClone(data);
          if (c === "get_purge_settings") return {settings: {enabled: false, presetPosition: "head", presetText: "", rewriteRules: []}};
          if (c === "read_transcript") return {workspaceId: "1", workspaceEpoch: "7", revision: 2, entries: [], nextAfterRevision: null};
          if (c === "list_provider_models") return {status:"listed",models:["fixture-one","fixture-two"]};
          if (c === "create_provider_profile") {
            data.catalogRevision += 3;
            const row = {
              id: "10", revision: 3, model: p.model, mode: p.mode, state: "enabled",
              credentialStatus: p.mode === "anonymous" ? "anonymous" : "ready",
              ...(localEnabled ? {transport: p.transport} : {}),
            };
            data.profiles.push(row);
            data.activeProfileId = "10";
            data.activeProfileRevision = 3;
            return {status: "activated", catalogRevision: data.catalogRevision, profileId: "10", profileRevision: 3};
          }
          if (c === "preview_purge_settings") {
            return {text: p.settings.presetText + "\n\n" + p.text, rewrites: 0, presetInjected: Boolean(p.settings.presetText)};
          }
          throw Error("unexpected preset fixture command " + c);
        },
      };
    }, localEnabled);
    const page = await context.newPage();
    const errs = [], foreign = [];
    page.on("pageerror", () => errs.push("page-error"));
    await page.route("**/*", route => {
      if (new URL(route.request().url()).origin !== origin) {
        foreign.push("unexpected-origin");
        return route.abort();
      }
      return route.continue();
    });
    await page.goto(origin);
    await page.getByText("原生状态已读取", {exact: true}).waitFor();
    if (width <= 720) await page.locator("#open-nav").click();
    await page.getByRole("button", {name: "设置", exact: true}).click();
    await page.locator("#provider-controls").waitFor({state: "visible"});
    assert.equal(await page.locator('[data-provider-preset="ollama"]').isHidden(), !localEnabled);
    assert.equal(await page.locator('[data-provider-preset="lmstudio"]').isHidden(), !localEnabled);
    assert.equal(await page.locator("#pi-open").isVisible(),localEnabled);
    await page.click("#command-palette-open");
    await page.fill("#command-query","连接本机 pi");
    assert.equal(await page.locator("#command-results [role=option]").count(),localEnabled ? 1 : 0);
    if(localEnabled){
      await page.press("#command-query","Enter");
      await page.locator("#pi-link").waitFor();
      assert.ok(await page.locator("#pi-link").evaluate(el=>document.activeElement===el));
      await page.press("#pi-link","Escape");
      await page.locator("#pi-dialog").waitFor({state:"hidden"});
    }else{
      await page.press("#command-query","Escape");
      assert.ok(await page.locator("#command-palette").isHidden());
    }
    assert.ok(await page.evaluate(()=>!window.__presetFixture.calls.some(x=>x.c==="pi_session_request")));
    if(localEnabled){
      const secret="b".repeat(64);
      await page.click("#pi-open");
      await page.fill("#pi-link","http://127.0.0.1:45678/#"+secret);
      await page.press("#pi-link","Enter");
      await page.locator("#pi-text").waitFor();
      assert.equal(await page.inputValue("#pi-link"),"");
      assert.equal(await page.locator("#pi-log img").count(),0);
      assert.equal(await page.locator("#pi-log p").textContent(),"<img src=x>");
      await page.fill("#pi-text","private test");
      await page.press("#pi-text","Control+Enter");
      await page.waitForFunction(()=>document.getElementById("pi-text").value==="");
      assert.equal(await page.evaluate(()=>window.__presetFixture.calls.filter(x=>x.c==="pi_session_request"&&x.p.action==="send").length),1);
      // A long model name and expanded tools must not push the session controls off screen.
      await page.setViewportSize({width:320,height:480});
      await page.evaluate(()=>{
        Object.assign(window.__presetFixture.pi,{
          revision:"c".repeat(64),model:"model-".repeat(25),busy:true,
          tools:Array.from({length:80},(_,i)=>"tool-"+i),
          rows:Array.from({length:24},(_,i)=>({label:i%2?"pi":"你",text:"row "+i})),partial:"part one",
        });
      });
      await page.locator("#pi-stop:enabled").waitFor();
      await page.click("#pi-tools summary");
      assert.ok(await page.locator("#pi-dialog").evaluate(el=>
        el.scrollWidth<=el.clientWidth && el.scrollHeight<=el.clientHeight &&
        document.getElementById("pi-stop").getBoundingClientRect().bottom<=innerHeight &&
        document.getElementById("pi-log").clientHeight>0));
      assert.equal(await page.locator("#pi-tool-count").textContent(),"80");
      assert.equal(await page.locator("#pi-model").textContent(),"fixture / "+"model-".repeat(25));
      // Only the streaming row changes while the reader is looking at older messages.
      const log=page.locator("#pi-log");
      await page.waitForFunction(()=>{
        const el=document.getElementById("pi-log");
        return el.scrollTop>0 && el.scrollHeight-el.clientHeight-el.scrollTop<2;
      });
      const first=await log.locator("article").first().elementHandle();
      await log.evaluate(el=>{el.scrollTop=0});
      await page.locator("#pi-latest").waitFor();
      await page.evaluate(()=>{window.__presetFixture.pi.partial="part two"});
      await log.getByText("part two",{exact:true}).waitFor();
      assert.ok(await first.evaluate(el=>el.isConnected));
      assert.equal(await log.evaluate(el=>el.scrollTop),0);
      await page.click("#pi-latest");
      await page.locator("#pi-latest").waitFor({state:"hidden"});
      await page.click("#pi-stop");
      assert.equal(await page.evaluate(()=>window.__presetFixture.calls.filter(x=>x.c==="pi_session_request"&&x.p.action==="stop").length),1);
      await page.click("#pi-close");
      await page.waitForFunction(()=>!document.getElementById("pi-log").childElementCount);
      assert.equal(await page.locator("#pi-model").textContent(),"");
      assert.equal(await page.locator("#pi-title").getAttribute("title"),null);
      await page.setViewportSize({width,height:760});
      assert.equal(await page.evaluate(key=>JSON.stringify(localStorage).includes(key),secret),false);
    }
    // Manual destination changes clear a key typed for the previous host.
    // They do not mutate saved profiles or dispatch anything.
    await page.locator("#provider-endpoint").fill("https://first.invalid/v1/chat/completions");
    await page.locator("#provider-key").fill("previous-destination-draft");
    const beforeEdit=await page.evaluate(()=>window.__presetFixture.calls.length);
    await page.locator("#provider-endpoint").fill("https://second.invalid/v1/chat/completions");
    assert.equal(await page.locator("#provider-key").inputValue(),"");
    await page.getByText("服务地址已变更，已清除创建配置的 API Key。请核对地址后重新输入。",{exact:true}).waitFor();
    assert.equal(await page.evaluate(()=>window.__presetFixture.calls.length),beforeEdit);
    // New template clears both scoped transient drafts, focuses #provider-key, no IPC.
    await page.locator("#provider-choice").selectOption("9");
    await page.locator("#provider-activate-key").fill("saved-profile-draft");
    await page.locator("#provider-key").fill("should-be-cleared");
    const callsBefore = await page.evaluate(() => window.__presetFixture.calls.length);
    await page.locator('[data-provider-preset="deepseek"]').click();
    assert.equal(await page.locator("#provider-endpoint").inputValue(), "https://api.deepseek.com/v1/chat/completions");
    assert.equal(await page.locator("#provider-model").inputValue(), "deepseek-chat");
    assert.equal(await page.locator("#provider-mode").inputValue(), "bearer-required");
    assert.equal(await page.locator("#provider-key").inputValue(), "");
    assert.equal(await page.locator("#provider-activate-key").inputValue(),"");
    assert.equal(await page.evaluate(() => document.activeElement?.id), "provider-key");
    assert.equal(await page.evaluate(() => window.__presetFixture.calls.length), callsBefore);
    assert.equal(await page.locator("#model-listing").isVisible(),localEnabled);
    if (localEnabled) {
      await page.locator("#model-listing summary").click();
      await page.locator("#listing-url").fill("https://api.deepseek.com/v1/models");
      for(const id of ["listing-key","provider-key","provider-activate-key"])
        await page.locator("#"+id).fill("temporary-draft");
      await page.locator('[data-settings-filter="security"]').click();
      await page.locator("#settings-providers").click();
      for(const id of ["listing-key","provider-key","provider-activate-key","listing-url"])
        assert.equal(await page.locator("#"+id).inputValue(),"");
      assert.equal(await page.locator("#provider-endpoint").inputValue(),"https://api.deepseek.com/v1/chat/completions");
      await page.locator("#listing-url").fill("https://api.deepseek.com/v1/models");
      await page.locator("#listing-key").fill("synthetic-once");
      await page.locator("#listing-request").click();
      await page.locator("#listing-results").waitFor();
      assert.equal(await page.locator("#listing-key").inputValue(),"");
      assert.equal(await page.locator("#provider-model").inputValue(),"deepseek-chat");
      await page.locator("#listing-results").selectOption("fixture-two");
      assert.equal(await page.locator("#provider-model").inputValue(),"fixture-two");
      assert.deepEqual(await page.evaluate(()=>window.__presetFixture.calls.filter(x=>x.c==="list_provider_models").map(x=>x.p)),
        [{expectedCatalogRevision:1,endpoint:"https://api.deepseek.com/v1/chat/completions",listing:"https://api.deepseek.com/v1/models",transport:"public-https",credential:"synthetic-once"}]);
      assert.equal(await page.evaluate(()=>window.__presetFixture.calls.some(x=>x.c==="create_provider_profile")),false);
      assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("synthetic-once")),false);
      await page.locator('[data-provider-preset="ollama"]').click();
      assert.equal(await page.locator("#listing-results").isHidden(),true);
      assert.equal(await page.locator("#listing-url").inputValue(),"");
      assert.equal(await page.locator("#listing-key").isHidden(),true);
      assert.equal(await page.locator("#provider-transport").inputValue(), "local-loopback-anonymous");
      assert.equal(await page.locator("#provider-key").isHidden(), true);
      assert.equal(await page.locator("#provider-endpoint").inputValue(), "http://127.0.0.1:11434/v1/chat/completions");
      assert.equal(await page.locator("#provider-model").inputValue(), "qwen2.5:7b");
      await page.locator("#provider-create-submit").click();
      await page.getByText("模型配置已启用，发送前仍需原生确认。", {exact: true}).waitFor();
      const created = await page.evaluate(() => window.__presetFixture.calls.find(x => x.c === "create_provider_profile"));
      assert.deepEqual(created.p, {
        expectedCatalogRevision: 1,
        endpoint: "http://127.0.0.1:11434/v1/chat/completions",
        model: "qwen2.5:7b",
        mode: "anonymous",
        credential: null,
        transport: "local-loopback-anonymous",
      });
    }
    // Purge templates populate draft, trigger preview IPC cleanly, never auto-save.
    await page.locator('[data-settings-filter="all"]').click();
    await page.locator("#purge-advanced > summary").click();
    await page.locator('[data-purge-template="review"]').click();
    const reviewPreset = await page.locator("#purge-preset").inputValue();
    assert.ok(reviewPreset.includes("代码审查"));
    await page.locator("#purge-preview-section > summary").click();
    await page.locator("#purge-sample").fill("Test diff");
    await page.locator("#purge-preview").click();
    await page.locator("#purge-preview-output").waitFor({state: "visible"});
    assert.equal(await page.locator("#purge-result").inputValue(), reviewPreset + "\n\nTest diff");
    await page.locator('[data-purge-template="clear"]').click();
    assert.equal(await page.locator("#purge-preset").inputValue(), "");
    assert.equal(await page.locator("#purge-preview-output").isHidden(), true);
    const allCalls = await page.evaluate(() => window.__presetFixture.calls);
    assert.equal(allCalls.some(x => x.c === "set_purge_settings"), false);
    const previewCall = allCalls.find(x => x.c === "preview_purge_settings");
    assert.equal(previewCall.p.settings.presetText, reviewPreset);
    assert.equal(await page.evaluate(() => JSON.stringify(localStorage).includes("deepseek") || JSON.stringify(localStorage).includes("11434") || JSON.stringify(localStorage).includes("代码审查")), false);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    assert.deepEqual(errs, []);
    assert.deepEqual(foreign, []);
    await context.close();
    console.log("PIXH provider presets & Purge templates PASS", width, localEnabled);
  }
  // Explicit anonymous-only model discovery. Synthetic exact IPC only,
  // no actual provider network or OS-dialog claim.
  for(const [width,scenario] of [[1280,"listed"],[390,"denied"],[320,"changed"],[390,"keyed"],[320,"absent"],[320,"focus-moved"]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(scenario=>{
      const keyed=scenario==="keyed";
      const s={schema:1,revision:2,workspaces:[],selectedWorkspaceId:null,runs:[],capabilities:{runtime:true,teams:false,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,...(scenario==="absent"?{}:{modelDiscovery:true})}};
      const data={runtimeEnabled:true,transcriptBody:true,sessionUncertain:false,catalogRevision:3,activeProfileId:"1",activeProfileRevision:3,profiles:[{id:"1",revision:3,model:"fixture-model",mode:keyed?"bearer-required":"anonymous",state:"enabled",credentialStatus:keyed?"ready":"anonymous",transport:keyed?"public-https":"local-loopback-anonymous"}]};
      const calls=[];let release=null;window.__discovery={calls,waiting:()=>!!release,finish(){release();release=null;}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return structuredClone(data);
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(c==="discover_provider_models"){
          if(keyed||scenario==="absent"||JSON.stringify(p)!==JSON.stringify({expectedCatalogRevision:3,profileId:"1",profileRevision:3,destination:"http://127.0.0.1:4446/explicit/models"}))throw Error("unexpected request");
          const receipt={catalogRevision:3,profileId:"1",profileRevision:3};
          if(scenario==="focus-moved")await new Promise(resolve=>release=resolve);
          if(scenario==="denied")return {status:"denied",...receipt};
          if(scenario==="changed"){data.catalogRevision=4;data.activeProfileId=null;data.activeProfileRevision=null;data.profiles[0].credentialStatus="missing"}
          return {status:"listed",...receipt,modelIds:["fixture-model","other/model"]};
        }
        throw Error("unexpected command");
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    await page.locator("#mode-tab-settings").click();
    const panel=page.locator("#model-discovery"),form=page.locator("#model-discovery-form"),input=page.locator("#model-discovery-destination");
    assert.equal(await page.evaluate(()=>window.__discovery.calls.some(({c})=>c==="discover_provider_models")),false);
    if(scenario==="absent")assert.equal(await panel.isVisible(),false);
    else if(scenario==="keyed"){
      assert.equal(await panel.isVisible(),true);assert.equal(await form.isVisible(),false);
      await page.getByText("需连接匿名服务商；当前不支持带密钥的模型列表请求。",{exact:true}).waitFor();
    }else{
      await form.waitFor();assert.equal(await input.inputValue(),"");
      await input.fill("http://localhost:4446/models");assert.equal(await page.locator("#model-discovery-submit").isEnabled(),false);
      await input.fill("http://127.0.0.1:4446/explicit/models");
      await page.locator("#model-discovery-submit").focus();await page.keyboard.press("Enter");
      if(scenario==="focus-moved"){
        await page.waitForFunction(()=>window.__discovery.waiting());
        await page.locator("#mode-tab-settings").focus();
        await page.evaluate(()=>window.__discovery.finish());
      }
      if(["listed","focus-moved"].includes(scenario)){
        await page.getByText("已读取 2 个模型 ID；未更改当前模型配置。",{exact:true}).waitFor();
        assert.deepEqual(await page.locator("#model-discovery-results li").allTextContents(),["fixture-model","other/model"]);
        await page.waitForFunction(expected=>document.activeElement.id===expected,scenario==="focus-moved"?"mode-tab-settings":"model-discovery-destination");
        assert.equal(await input.inputValue(),"");
        await page.locator("#mode-tab-chat").click();await page.locator("#mode-tab-settings").click();
        assert.equal(await page.locator("#model-discovery-results").isHidden(),true);
      }else if(scenario==="denied"){
        await page.getByText("未批准读取；未发送模型列表请求。",{exact:true}).waitFor();
        await page.waitForFunction(()=>document.activeElement.id==="model-discovery-destination");
        assert.equal(await page.locator("#model-discovery-results").isHidden(),true);
      }else{
        await page.getByText("需连接匿名服务商；当前不支持带密钥的模型列表请求。",{exact:true}).waitFor();
        await page.waitForFunction(()=>document.activeElement.id==="provider-refresh");
        assert.equal(await page.locator("#model-discovery-results").isHidden(),true);
      }
    }
    const mutations=await page.evaluate(()=>window.__discovery.calls.filter(({c})=>!["get_snapshot","get_provider_profiles","get_purge_settings"].includes(c)));
    assert.deepEqual(mutations,["absent","keyed"].includes(scenario)?[]:[{c:"discover_provider_models",p:{expectedCatalogRevision:3,profileId:"1",profileRevision:3,destination:"http://127.0.0.1:4446/explicit/models"}}]);
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("4446")),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);
    await context.close();console.log("PIXH model discovery PASS (synthetic IPC)",width,scenario);
  }
  // Native local signed plugin management UI. Synthetic exact management
  // DTO and source/stamp transitions only; no actual picker, signature or
  // package execution claim in this browser fixture.
  for(const [width,scenario] of [[1280,"lifecycle"],[390,"denied-tamper"],[320,"stale"],[390,"unknown"],[320,"recovery"],[390,"absent"]]){
    const context=await browser.newContext({viewport:{width,height:844}});
    await context.addInitScript(scenario=>{
      const h=c=>c.repeat(64),id="pixh.plugin.redact",sessionId="1".repeat(32),source={sourceId:"local_pixh",signerId:"pixh_signer",signerKeySha256:h("a"),pluginIds:[id]};
      const pack=(version,hash,state=null)=>({plugin_id:id,kind:"core_wasm",abi:"core1_v1",version,source_id:source.sourceId,signer_id:source.signerId,signer_key_sha256:source.signerKeySha256,state,
        pack_sha256:h(hash),manifest_sha256:h("b"),payload_sha256:h("c"),pack_bytes:1000,required_capabilities:["redact_context"],optional_capabilities:[]});
      const v1=pack("1.0.0","1"),v2=pack("2.0.0","2");let session=false,openCount=0,importCount=0,changeCount=0,revision=0,offer=null,current=null,rollback=null,recovery=false;
      const s={schema:1,revision:0,workspaces:[],selectedWorkspaceId:null,runs:[],capabilities:{runtime:false,teams:false,workspaces:true,transcript:true,modelSetup:true,modelDisconnect:true,modelLocalTransport:true,...(scenario==="absent"?{}:{pluginManagement:true})}};
      const calls=[],requests=new Set(),stamp=()=>({revision:String(revision),stateSha256:h(String(revision%10))});
      const inventory=()=>({managementOnly:true,sessionId,status:recovery?"needs_recovery":"ready",stamp:recovery?null:stamp(),
        installed:recovery||!current?[]:[structuredClone(current)],offers:recovery||!offer?[]:[structuredClone(offer)],
        rollbackCandidates:recovery||!rollback?[]:[structuredClone(rollback)],trustedSources:[source]});
      window.__plugin={calls,tamper(){recovery=true}};
      window.pixhHost={invoke:async(c,p)=>{
        calls.push({c,p});
        if(c==="get_snapshot")return structuredClone(s);
        if(c==="get_provider_profiles")return {runtimeEnabled:false,transcriptBody:false,sessionUncertain:false,catalogRevision:null,profiles:[],activeProfileId:null,activeProfileRevision:null};
        if(c==="get_purge_settings")return {settings:{enabled:false,presetPosition:"head",presetText:"",rewriteRules:[]}};
        if(scenario==="absent")throw Error("unexpected plugin command");
        if(c==="get_plugin_inventory"){if(Object.keys(p).length!==0)throw Error();if(!session)throw "native plugin session not opened";return inventory()}
        if(c==="open_plugin_management"){
          if(Object.keys(p).length!==0||session)throw Error();openCount++;
          if(scenario==="denied-tamper"&&openCount===1)throw "native plugin trust not approved";
          session=true;return inventory();
        }
        if(c==="import_plugin_offer"){
          if(Object.keys(p).length!==2||!session||p.sessionId!==sessionId||p.sourceId!==source.sourceId||recovery)throw Error();
          importCount++;
          if(scenario==="denied-tamper"&&importCount===1)throw "native plugin package or trust unverified";
          offer=scenario==="lifecycle"&&importCount>1?v2:v1;return inventory();
        }
        if(c==="review_plugin_change"){
          if(!session||recovery||Object.keys(p).length!==8||p.sessionId!==sessionId||p.revision!==String(revision)||p.stateSha256!==stamp().stateSha256||p.pluginId!==id||
            !/^[0-9a-f]{32}$/.test(p.requestId)||requests.has(p.requestId)||p.expectedPreviousPackSha256!==(current?.pack_sha256??null))throw Error("wrong review payload");
          requests.add(p.requestId);changeCount++;
          const beforeStamp=stamp();
          if(scenario==="stale"){revision++;throw "native plugin state changed; refresh";}
          if(scenario==="denied-tamper"&&changeCount===1)throw "native plugin review denied";
          const action=p.action;
          const expectedNext=action==="install"||action==="update"?offer?.pack_sha256:action==="rollback"?rollback?.pack_sha256:null;
          if(p.proposedNextPackSha256!==expectedNext)throw Error("wrong next digest");
          if(action==="install"){if(current||!offer)throw Error();current={...offer,state:"installed_inactive"}}
          else if(action==="update"){if(!current||!offer)throw Error();rollback={...current};current={...offer,state:current.state}}
          else if(action==="disable"){if(current?.state!=="installed_inactive")throw Error();current={...current,state:"disabled"};if(rollback)rollback={...rollback,state:"disabled"}}
          else if(action==="reopen_inactive"){if(current?.state!=="disabled")throw Error();current={...current,state:"installed_inactive"};if(rollback)rollback={...rollback,state:"installed_inactive"}}
          else if(action==="rollback"){if(!rollback)throw Error();current=rollback;rollback=null}
          else if(action==="remove"){if(!current)throw Error();current=null;rollback=null}
          else throw Error("unsupported plugin action");
          revision++;
          const receipt={managementOnly:true,outcome:scenario==="unknown"?"unknown":"applied",requestId:p.requestId,action,pluginId:id,beforeStamp,
            afterStamp:scenario==="unknown"?null:stamp(),verifiedAfter:scenario==="unknown"?null:current&&structuredClone(current)};
          return receipt;
        }
        if(c==="close_plugin_management"){
          if(Object.keys(p).length!==1||!session||p.sessionId!==sessionId)throw Error();session=false;offer=null;return {managementOnly:true,sessionClosed:true}
        }
        throw Error("unexpected command");
      }};
    },scenario);
    const page=await context.newPage(),errs=[],foreign=[];
    page.on("pageerror",()=>errs.push("page-error"));await page.route("**/*",route=>{if(new URL(route.request().url()).origin!==origin){foreign.push("unexpected-origin");return route.abort()}return route.continue()});
    await page.goto(origin);await page.getByText("原生状态已读取",{exact:true}).waitFor();
    await page.locator("#mode-tab-settings").click();await page.locator('[data-settings-filter="plugins"]').click();
    const card=page.locator("#plugin-management-card"),refresh=page.locator("#plugin-management-refresh"),
      open=page.locator("#plugin-management-open"),importButton=page.locator("#plugin-offer-import"),close=page.locator("#plugin-management-close"),
      action=name=>page.locator(`[id="plugin-${name}-pixh.plugin.redact"]`);
    const noPluginCalls=()=>page.evaluate(()=>window.__plugin.calls.filter(({c})=>c.includes("plugin")));
    assert.deepEqual(await noPluginCalls(),[]);
    if(scenario==="absent")assert.equal(await card.isVisible(),false);
    else{
      await card.waitFor();assert.equal(await open.isEnabled(),false);
      await refresh.click();await page.waitForFunction(()=>!document.getElementById("plugin-management-open").disabled);
      await open.click();
      if(scenario==="denied-tamper"){
        await page.getByText("未批准或已取消信任选择；会话未开启。",{exact:true}).waitFor();await open.click();
      }
      await page.getByText("本次信任会话已建立。只管理已核验安装包，不执行插件。",{exact:true}).waitFor();
      assert.equal(await page.locator("#plugins-status-card button").count(),0);
      assert.equal(await page.locator("#plugin-installed-list li").textContent(),"暂无已核验安装记录。");
      await importButton.click();
      if(scenario==="denied-tamper"){
        await page.getByText("签名安装包未通过校验；候选和安装记录未变更。",{exact:true}).waitFor();
        assert.equal(await action("install").count(),0);await importButton.click();
      }
      await action("install").waitFor();await action("install").focus();await page.keyboard.press("Enter");
      if(scenario==="stale"){
        await page.getByText("原生插件目录或审核已变更。请重新读取并人工核对，不自动重试。",{exact:true}).waitFor();
        await refresh.click();await page.locator("#plugin-management-reconcile").waitFor();
        assert.equal(await action("install").isEnabled(),false);await page.locator("#plugin-management-reconcile").click();
      }else if(scenario==="unknown"){
        await page.getByText("插件变更结果未确认。仅可读取实际目录核对，不自动重发。",{exact:true}).waitFor();
        await refresh.click();await page.getByText("已安装 · 未激活",{exact:false}).waitFor();
        assert.equal(await action("disable").isEnabled(),false);await page.locator("#plugin-management-reconcile").click();
      }else if(scenario==="denied-tamper"){
        await page.getByText("未批准本次插件变更，实际目录保持不变。",{exact:true}).waitFor();
        assert.equal(await page.locator("#plugin-installed-list li").textContent(),"暂无已核验安装记录。");
        assert.equal(await page.evaluate(()=>document.activeElement.id),"plugin-install-pixh.plugin.redact","denied plugin change restores exact same action");
      }else{
        await page.getByText("安装 · pixh.plugin.redact 已由实际目录核验；不执行插件。",{exact:true}).waitFor();
        assert.equal(await page.evaluate(()=>document.activeElement.id),"plugin-management-refresh","removed install action falls back to non-destructive readback");
        if(scenario==="recovery"){
          await page.evaluate(()=>window.__plugin.tamper());await refresh.click();
          await page.getByText("原生目录需要恢复或信任/签名校验未通过。无法安全管理；本界面不提供未经验证的恢复操作。请关闭会话并核对本机目录。",{exact:true}).waitFor();
          assert.equal(await action("remove").count(),0);assert.equal(await importButton.isEnabled(),false);
        }else{
          await importButton.click();await action("update").waitFor();await action("update").click();
          await page.getByText("核验并更新 · pixh.plugin.redact 已由实际目录核验；不执行插件。",{exact:true}).waitFor();
          await action("disable").click();await page.getByText("禁用 · pixh.plugin.redact 已由实际目录核验；不执行插件。",{exact:true}).waitFor();
          await action("reopen_inactive").click();await page.getByText("恢复为未激活 · pixh.plugin.redact 已由实际目录核验；不执行插件。",{exact:true}).waitFor();
          await action("rollback").click();await page.getByText("回滚 · pixh.plugin.redact 已由实际目录核验；不执行插件。",{exact:true}).waitFor();
          assert.equal(await action("rollback").count(),0);await action("remove").click();
          await page.getByText("移除 · pixh.plugin.redact 已由实际目录核验；不执行插件。",{exact:true}).waitFor();
        }
      }
      await close.click();await page.getByText("本次信任会话已关闭并核验；已安装包仍保留，不会自动执行。",{exact:true}).waitFor();
    }
    const calls=await noPluginCalls(),writes=calls.filter(({c})=>c==="review_plugin_change");
    assert.deepEqual(writes.map(({p})=>p.action),scenario==="lifecycle"?["install","update","disable","reopen_inactive","rollback","remove"]:scenario==="absent"?[]:["install"]);
    assert.equal(calls.some(({p})=>p&&Object.keys(p).some(key=>["approved","path","trust","credential","publicKeyHex"].includes(key))),false);
    assert.equal(await page.evaluate(()=>JSON.stringify(localStorage).includes("pixh.plugin.redact")),false);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    assert.deepEqual(errs,[]);assert.deepEqual(foreign,[]);await context.close();console.log("PIXH native plugin management PASS (synthetic IPC)",width,scenario);
  }
  // Track 4: GPT-style mode strip, draft preservation, refill-to-composer,
  // rich safe Markdown, Settings categories, honest status cards & responsive layout.
  for (const [width, colorScheme, withNative] of [[1280, "light", false], [390, "dark", true], [320, "light", true]]) {
    const context = await browser.newContext({viewport: {width, height: 780}, colorScheme});
    if (withNative) {
      await context.addInitScript(() => {
        const snap = {
          schema: 1, revision: 2,
          workspaces: [{id: "1", workspaceEpoch: "7", title: "UX workspace"}],
          selectedWorkspaceId: "1", runs: [],
          capabilities: {
            runtime: true, teams: true, transcript: true, workspaces: true,
            modelSetup: true, modelDisconnect: true, projectReadOnly: true, teamCatalog: true,
          },
        };
        window.pixhHost = {
          invoke: async (c) => {
            if (c === "get_snapshot") return structuredClone(snap);
            if (c === "get_provider_profiles") return {runtimeEnabled: true, transcriptBody: true, sessionUncertain: false, catalogRevision: 1, activeProfileId: null, activeProfileRevision: null, profiles: []};
            if (c === "get_purge_settings") return {settings: {enabled: false, presetPosition: "head", presetText: "", rewriteRules: []}};
            if (c === "read_transcript") return {workspaceId: "1", workspaceEpoch: "7", revision: 2, entries: [], nextAfterRevision: null};
            if (c === "get_team_catalog_capabilities") return {schema: 1, workspaceId: "1", workspaceEpoch: "7", revision: 2, capabilities: {teamCatalog: true, teamExecution: false, teamReview: false}};
            if (c === "read_team_catalog") return {workspaceId: "1", workspaceEpoch: "7", revision: 2, members: [], tasks: []};
            if (c === "get_project_status") return {authorized: false, rootLabel: null};
            throw Error("unexpected ux fixture command " + c);
          },
        };
      });
    }
    const page = await context.newPage();
    const errs = [], foreign = [];
    page.on("pageerror", () => errs.push("page-error"));
    await page.route("**/*", route => {
      if (new URL(route.request().url()).origin !== origin) {
        foreign.push("unexpected-origin");
        return route.abort();
      }
      return route.continue();
    });
    const fits = async () => assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, "horizontal overflow at " + width);
    await page.goto(origin);
    if (withNative) await page.getByText("原生状态已读取", {exact: true}).waitFor();
    await fits();
    // 1. Mode strip reflects real capability state truthfully.
    assert.equal(await page.locator('[data-mode-badge="chat"]').textContent(), withNative ? "本地笔记" : "本地模式");
    assert.equal(await page.locator('[data-mode-badge="native-chat"]').textContent(), withNative ? "受控只读项目" : "需桌面端");
    assert.equal(await page.locator('[data-mode-badge="team"]').textContent(), withNative ? "团队目录" : "本地看板");
    assert.equal(await page.locator('[data-mode-badge="settings"]').textContent(), withNative ? "模型已启用" : "本地设置");
    // 2. Unsent #prompt draft & selection survive mode strip switches.
    if (withNative) await page.locator("#mode-tab-chat").click();
    const prompt = page.locator("#prompt");
    await prompt.fill("跨视图保留的草稿内容");
    await prompt.evaluate(el => el.setSelectionRange(1, 5));
    await page.locator("#mode-tab-team").click();
    assert.equal(await page.locator("#mode-tab-team").getAttribute("aria-selected"), "true");
    await fits();
    await page.locator("#mode-tab-settings").click();
    assert.equal(await page.locator("#mode-tab-settings").getAttribute("aria-selected"), "true");
    await fits();
    // 3. Settings category filters & honest read-only status cards.
    await page.locator('[data-settings-filter="security"]').click();
    assert.equal(await page.locator("#security-status-card").isVisible(), true);
    assert.equal(await page.locator("#plugins-status-card").isHidden(), true);
    assert.equal(await page.locator("#security-status-card button, #security-status-card input").count(), 0);
    const capText = await page.locator("#capability-status-list").textContent();
    assert.ok(capText.includes(withNative ? "已启用" : "浏览器本地模式"));
    await page.locator('[data-settings-filter="plugins"]').click();
    assert.equal(await page.locator("#plugins-status-card").isVisible(), true);
    assert.equal(await page.locator("#security-status-card").isHidden(), true);
    assert.equal(await page.locator("#plugins-status-card button, #plugins-status-card input").count(), 0);
    assert.ok((await page.locator("#plugins-status-card").textContent()).includes("Wave 2"));
    await page.locator('[data-settings-filter="data"]').click();
    assert.equal(await page.locator("#export").isVisible(), true);
    await page.locator('[data-settings-filter="purge"]').click();
    assert.equal(await page.locator(withNative ? "#purge-card" : "#settings-filter-empty").isVisible(), true);
    await page.locator('[data-settings-filter="all"]').click();
    assert.equal(await page.locator("#security-status-card").isVisible(), true);
    assert.equal(await page.locator("#plugins-status-card").isVisible(), true);
    await fits();
    // 4. Return to chat via mode strip and confirm draft + selection preserved.
    await page.locator("#mode-tab-chat").click();
    assert.equal(await prompt.inputValue(), "跨视图保留的草稿内容");
    assert.deepEqual(await prompt.evaluate(el => [el.selectionStart, el.selectionEnd]), [1, 5]);
    // 5. Rich safe Markdown rendering (table, task list, blockquote, safe vs unsafe link, code copy).
    const rich = [
      "## 摘要",
      "> 第一行",
      "> 第二行",
      "- [ ] 待完成",
      "- [x] 已完成",
      "| 列 A | 列 B |",
      "| :--- | ---: |",
      "| [安全](https://example.com) | [危险](javascript:alert(1)) |",
      "```js",
      "const ok = true;",
      "```",
    ].join("\n");
    await prompt.fill(rich);
    await prompt.press("Enter");
    const msg = page.locator("#messages article").first();
    await msg.locator(".md-table-wrap table").waitFor();
    assert.equal(await msg.locator(".md-task-item input[type=checkbox]:disabled").count(), 2);
    assert.equal(await msg.locator(".md-task-item input[type=checkbox]:checked").count(), 1);
    assert.equal(await msg.locator("blockquote").textContent(), "第一行\n第二行");
    assert.equal(await msg.locator("a").count(), 1);
    assert.equal(await msg.locator("a").getAttribute("rel"), "noopener noreferrer");
    assert.ok((await msg.textContent()).includes("[危险](javascript:alert(1))"));
    assert.equal(await msg.locator(".markdown-code-lang").textContent(), "js");
    assert.equal(await msg.locator(".markdown-code-bar button").textContent(), "复制代码");
    await fits();
    // 6. 填入重试 fills #prompt, focuses it, and never auto-submits.
    await msg.locator(".message-refill").click();
    assert.equal(await prompt.inputValue(), rich);
    assert.equal(await page.evaluate(() => document.activeElement?.id), "prompt");
    assert.equal(await page.locator("#messages article").count(), 1);
    assert.equal(await page.evaluate(() => JSON.stringify(localStorage).includes("跨视图保留")), false);
    assert.deepEqual(errs, []);
    assert.deepEqual(foreign, []);
    await context.close();
    console.log("PIXH Track 4 workbench UX PASS", width, colorScheme, withNative ? "native" : "local");
  }
}finally{await browser?.close();await new Promise(ok=>server.close(ok))}
