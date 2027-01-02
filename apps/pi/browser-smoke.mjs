import assert from "node:assert/strict";
import {openPixh} from "./extension.mjs";
const {chromium} = await import(process.env.PIXH_TEST_PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({executablePath:process.env.PIXH_TEST_CHROMIUM});
const calls = [];
let busy = false;
const manager = {getSessionId:()=>"s",getLeafId:()=>"a",getBranch:()=>[
  {type:"message",message:{role:"user",content:"<img src=https://invalid.example>"}}
]};
const host = await openPixh({
  getActiveTools:()=>["read"],sendUserMessage:blocks=>{calls.push(blocks);busy=true},
},{sessionManager:manager,model:{id:"demo",provider:"test"},isIdle:()=>!busy,
   hasPendingMessages:()=>false,ui:{confirm:async()=>true},abort:()=>{busy=false}});
try {
  const page = await browser.newPage({viewport:{width:320,height:640}});
  const errors = [];
  page.on("pageerror",e=>errors.push(e.message));
  await page.route("**/*",route=>new URL(route.request().url()).origin===new URL(host.url).origin?
    route.continue():route.abort());
  await page.goto(host.url);
  await page.locator("article").waitFor();
  assert.equal(await page.locator("article img").count(),0);
  assert.equal(await page.evaluate(()=>location.hash),"");
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.fill("#draft","hello");
  await page.click("#send");
  await page.click("#stop");
  await page.waitForFunction(()=>document.querySelector("#stop").disabled);
  assert.deepEqual(calls,[[{type:"text",text:"hello"}]]);
  assert.equal(busy,false);
  assert.deepEqual(errors,[]);
  console.log("Pixh pi client send and stop passed");
} finally {
  host.close();
  await browser.close();
}
