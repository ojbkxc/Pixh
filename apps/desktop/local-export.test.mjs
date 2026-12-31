import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import vm from "node:vm";

const html=readFileSync(new URL("./index.html",import.meta.url),"utf8");
const app=readFileSync(new URL("./app.mjs",import.meta.url),"utf8");
const start=app.indexOf('$("export").onclick = () => {');
const end=app.indexOf("\n};",start);
assert.ok(start>=0&&end>start,"find the real browser-local export handler");
const handler=app.slice(start,end+3);

test("settings identifies browser-local export and explicitly excludes native data",()=>{
  assert.ok(html.includes('id="local-export-scope"'));
  assert.ok(html.includes("仅含当前浏览器中的对话笔记、手动任务和界面设置"));
  assert.ok(html.includes("不含原生工作区、原生对话记录、原生任务队列或团队目录"));
  assert.ok(html.includes('id="export" type="button" aria-describedby="local-export-scope">导出浏览器本地记录 JSON'));
});

async function exercise(readable){
  const state={schema:1,theme:"dark",active:"fixture-1",
    conversations:[{id:"fixture-1",title:"Synthetic note",messages:[{id:"fixture-2",kind:"local-note",text:"Only browser fixture",createdAt:"2026-12-31T00:00:00Z"}]}],
    tasks:[{id:"fixture-3",title:"Manual task",owner:"Fixture",status:"todo"}]};
  const button={},notices=[],revoked=[];
  let download=null,blob=null,timer=null,clicks=0;
  const link={click(){clicks++;download={href:this.href,filename:this.download}}};
  // Execute only the real export handler with synthetic local state. No
  // native bridge, snapshot, storage, credential or model API is available.
  vm.runInNewContext(handler,{
    state,readable,Blob,$:id=>{assert.equal(id,"export");return button},
    el:tag=>{assert.equal(tag,"a");return link},
    URL:{createObjectURL(value){blob=value;return "blob:synthetic-local-export"},
      revokeObjectURL(value){revoked.push(value)}},
    setTimeout(fn,ms){assert.equal(ms,1000);timer=fn},
    notify(message){notices.push(message)}
  });
  button.onclick();
  assert.equal(clicks,1);
  assert.deepEqual(download,{href:"blob:synthetic-local-export",filename:"pixh-workspace.json"});
  assert.equal(blob.type,"application/json");
  assert.equal(await blob.text(),JSON.stringify(state,null,2));
  assert.deepEqual(JSON.parse(await blob.text()),state);
  assert.equal(typeof timer,"function");
  timer();
  assert.deepEqual(revoked,["blob:synthetic-local-export"]);
  return notices;
}

test("browser-local export keeps exact original JSON, filename and action; no native reads",async()=>{
  assert.deepEqual(await exercise(true),["已生成浏览器本地记录导出文件（不含原生数据）。"]);
});
test("unreadable source export clearly identifies only current memory records",async()=>{
  assert.deepEqual(await exercise(false),["已生成当前内存记录导出文件（不含无法读取的原始记录或原生数据）。"]);
});
