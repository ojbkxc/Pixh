import vm from 'node:vm';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const source = readFileSync(new URL('./src-tauri/src/runtime-smoke.js', import.meta.url), 'utf8');
const questionOne='固定合成模型问题一',questionTwo='固定合成取消问题二',full='固定合成完整回复🙂 '.repeat(300);
async function run(kind){
 let now=0,phase=0,sends=0,cancels=0,finished=false;const marks=[],failed=[];
 const first={runId:'1',phase:'closed',resultId:'5',termination:null,cancelRequested:false};
 const second={runId:'2',phase:'dispatch-uncertain',resultId:null,termination:null,cancelRequested:false};
 const messages=[{id:'3',role:'user',text:questionOne},{id:'5',role:'assistant',replyTo:'3',text:full}];
 function status(){
  if(phase===0)return {revision:2,runtime:true,model:'fixture-model',posts:0,messages:[],first:null,second:null};
  if(phase===1){if(kind==='poll')return {revision:4};
   const c={revision:5,posts:1,first:{...first},messages:messages.map(x=>({...x}))};
   if(kind==='count')c.posts=0;
   if(kind==='result')c.first.resultId='7';
   if(kind==='metadata')c.messages[1].replyTo='7';
   if(kind==='text')c.messages[1].text='wrong';
   return c;}
  if(phase===2)return {revision:7,posts:2,second};
  return {revision:9,posts:2,second:{...second,phase:'closed',cancelRequested:true,termination:'remote-outcome-unknown'},messages:[...messages,{id:'6',role:'user',text:questionTwo}]};
 }
 const invoke=async (name,args)=>{
  if(name==='runtime_smoke_diagnostic'){(args.failed?failed:marks).push(args.code);return {};}
  if(name==='runtime_smoke_status')return status();
  if(name==='runtime_smoke_send'){sends++;phase=args.scenario;return phase===1?{userMessageId:'3',runId:'1',revision:4}:{userMessageId:'6',runId:'2',revision:7};}
  if(name==='runtime_smoke_cancel'){cancels++;phase=3;return {runId:'2',revision:8};}
  if(name==='runtime_smoke_finish'){finished=true;return {};}
  throw Error('unexpected');
 };
 const w={__TAURI__:{core:{invoke}}};w.top=w;
 vm.runInNewContext(source,{window:w,document:{readyState:'complete',querySelector:()=>true,title:'Pixh'},Date:{now:()=>now},setTimeout:(f,ms)=>{now+=ms;queueMicrotask(f);},Promise,Error});
 for(let i=0;i<5000 && !finished && failed.length===0;i++)await Promise.resolve();
 return {sends,cancels,finished,marks,failed};
}

for (const [kind, code] of [['poll',102],['count',109],['result',110],['metadata',111],['text',112]]) {
  test(`first response diagnostic class ${kind}`, async () => {
    const r = await run(kind);
    assert.deepEqual(r.failed,[code]);
    assert.equal(r.sends,1);
    assert.equal(r.cancels,0);
    assert.equal(r.finished,false);
  });
}
test('unchanged successful private observer sequence', async () => {
  const r=await run('success');
  assert.deepEqual(r.marks,[100,101,102,103,104,105,106,107]);
  assert.deepEqual(r.failed,[]);
  assert.equal(r.sends,2);
  assert.equal(r.cancels,1);
  assert.equal(r.finished,true);
});
