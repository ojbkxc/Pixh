import test from "node:test";
import assert from "node:assert/strict";
import {piSessionPreview} from "./state.mjs";

const header = {type:"session",version:3,id:"session",cwd:"private"};
const user = {type:"message",id:"a",parentId:null,message:{role:"user",content:"hello"}};
const parse = (...rows) => piSessionPreview([header,...rows].map(x=>JSON.stringify(x)).join("\n"));

test("pi branches preserve shared history and omit hidden blocks, arguments and extension data",()=>{
  const s = parse(user,
    {type:"custom",id:"b",parentId:"a",data:"private"},
    {type:"message",id:"c",parentId:"b",message:{role:"assistant",content:[
      {type:"thinking",thinking:"private"},{type:"text",text:"ok"},
      {type:"toolCall",name:"read",arguments:{path:"private"}}]}},
    {type:"message",id:"d",parentId:"c",message:{role:"toolResult",isError:true,toolName:"read",content:"denied"}},
    {type:"compaction",id:"e",parentId:"a",summary:"short"});
  assert.deepEqual(s.leaves,["d","e"]);
  assert.deepEqual(s.branch("d").map(x=>x.body),["hello","ok\n工具调用 · read","denied"]);
  assert.equal(s.branch("d")[2].label,"工具失败 · read");
  assert.deepEqual(s.branch("e").map(x=>x.body),["hello","short"]);
  assert.deepEqual(s.branch("a"),[]);
});
test("pi rejects duplicate, orphan, cyclic, oversized and incompatible input",()=>{
  for (const invalid of [parse(user,user),parse({...user,parentId:"missing"}),parse({...user,parentId:"a"}),
    piSessionPreview('{"type":"session","version":4,"id":"s"}\n{}'),parse(user,null),
    parse({...user,padding:"x".repeat(1048576)})]) assert.equal(invalid,null);
});
