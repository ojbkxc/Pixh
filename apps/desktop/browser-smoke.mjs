import {createServer} from "node:http";
import {readFile} from "node:fs/promises";
import {fileURLToPath} from "node:url";
import assert from "node:assert/strict";
const playwrightModule=process.env.PIXH_TEST_PLAYWRIGHT_MODULE||"playwright";
const {chromium}=await import(playwrightModule);
const asset=new Map([["/","index.html"],["/index.html","index.html"],["/styles.css","styles.css"],["/pixh.png","pixh.png"],["/app.mjs","app.mjs"],["/state.mjs","state.mjs"],["/bridge.mjs","bridge.mjs"]]);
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
    await close();
    assert.equal(await prompt.inputValue(), "不要改动这段草稿");
    assert.equal(await page.locator("#messages article").count(), 0);
    assert.equal(await page.evaluate(() => JSON.stringify(localStorage)), saved);
    assert.equal(await page.locator("#preview-picker").inputValue(), "");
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
          const nodes = document.querySelectorAll("header, #chat, #composer, #prompt, .starters, #chat button");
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
}finally{await browser?.close();await new Promise(ok=>server.close(ok))}
