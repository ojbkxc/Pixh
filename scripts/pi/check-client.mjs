// Run in the disposable SDK directory. No user credentials or real provider.
import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {createServer} from "node:http";
import {createInterface} from "node:readline";
import {mkdtemp,writeFile} from "node:fs/promises";
import {tmpdir} from "node:os";
import {resolve} from "node:path";

const home = await mkdtemp(resolve(tmpdir(),"pixh-cli-fixture-"));
let requests = 0;
const api = createServer(async(req,res)=>{
  requests++;
  let raw = "";
  for await (const chunk of req) raw += chunk;
  assert.equal(req.url,"/v1/chat/completions");
  assert.deepEqual(JSON.parse(raw).messages.at(-1).content,[{type:"text",text:"Pixh test"}]);
  res.writeHead(200,{"Content-Type":"text/event-stream"});
  for (const [delta,finish_reason] of [[{role:"assistant",content:"Loopback reply"},null],[{},"stop"]]){
    const chunk={id:"fixture",object:"chat.completion.chunk",created:1,model:"demo",
      choices:[{index:0,delta,finish_reason}]};
    res.write("data: "+JSON.stringify(chunk)+"\n\n");
    if (!finish_reason) await new Promise(ok=>setTimeout(ok,1200));
  }
  res.end("data: [DONE]\n\n");
});
await new Promise(ok=>api.listen(0,"127.0.0.1",ok));
await writeFile(resolve(home,"models.json"),JSON.stringify({providers:{fixture:{
  baseUrl:"http://127.0.0.1:"+api.address().port+"/v1",api:"openai-completions",
  apiKey:"synthetic",models:[{id:"demo",name:"Fixture",contextWindow:32000,maxTokens:512}]
}}}));
const proc=spawn(process.execPath,[resolve("node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js"),"--mode","rpc","--no-tools","--no-session",
  "--no-extensions","--no-mcp","--no-skills","--no-context-files","--no-approve",
  "--provider","fixture","--model","demo","-e",resolve(process.argv[2])],
  {env:{PATH:process.env.PATH,HOME:home,PI_OFFLINE:"1",PI_CODING_AGENT_DIR:home}});
const send=data=>proc.stdin.write(JSON.stringify(data)+"\n");
let ready, confirms=0;
const link = new Promise(ok=>{ready=ok});
const timer=setTimeout(()=>{proc.kill();process.exit(1)},25000);
createInterface({input:proc.stdout}).on("line",line=>{
  const event=JSON.parse(line);
  if(event.method==="notify" && event.message.includes("127.0.0.1"))
    ready(new URL(event.message.split("\n").at(-1)));
  if(event.method==="confirm")
    send({type:"extension_ui_response",id:event.id,confirmed:++confirms===2});
});
try {
  send({type:"prompt",message:"/pixh",id:"launch"});
  const url=await link;
  assert.equal(url.hostname,"127.0.0.1");
  const post=(action,expected)=>fetch(url.origin+"/session",{method:"POST",redirect:"error",
    headers:{"Content-Type":"application/json",Origin:url.origin,Authorization:"Bearer "+url.hash.slice(1)},
    body:JSON.stringify({action,expected,text:"Pixh test"})});
  const state=await (await post("read")).json();
  assert.equal(state.provider,"fixture");
  assert.equal(state.model,"demo");
  assert.deepEqual(state.tools,[]);
  assert.equal((await post("send",state.revision)).status,403);
  assert.equal(requests,0);
  assert.equal((await post("send",state.revision)).status,200);
  let rows=[], streamed=false;
  for(let i=0;i<100;i++){
    const current=await (await post("read")).json();
    rows=current.rows;
    if (current.busy && current.partial === "Loopback reply") streamed=true;
    if(!current.busy && rows.length>=2)break;
    await new Promise(ok=>setTimeout(ok,100));
  }
  assert.equal(requests,1);
  assert.ok(streamed,"missing in-flight pi text");
  assert.deepEqual(rows.map(row=>row.text),["Pixh test","Loopback reply"]);
  console.log("Verified pi CLI denial, approval and a single synthetic loopback completion");
} finally {
  clearTimeout(timer);
  proc.kill();
  api.close();
  api.closeAllConnections();
}
