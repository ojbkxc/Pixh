import test from "node:test";
import assert from "node:assert/strict";
import {markdownBlocks,renderMarkdown} from "./markdown.mjs";
test("bounded display subset preserves text and code without interpreting URLs or HTML",()=>{
  const text="# Heading\n<script>alert(1)</script>\n- ![img](https://example.invalid/secret)\n- [link](javascript:alert(1))\n```rust\nfn main() { println!(\"<b>\"); }\n```";
  const blocks=markdownBlocks(text);
  assert.deepEqual(blocks.map(b=>b.kind),["heading","text","ul","code"]);
  assert.equal(blocks[1].text,"<script>alert(1)</script>");
  assert.deepEqual(blocks[2].items,["![img](https://example.invalid/secret)","[link](javascript:alert(1))"]);
  assert.equal(blocks[3].text,'fn main() { println!("<b>"); }');
  const nodes=[];const document={createElement(tag){const node={tag,children:[],attributes:{},append(...v){this.children.push(...v)},setAttribute(k,v){this.attributes[k]=v}};
    nodes.push(node);return node}};
  const copies=[];const rendered=renderMarkdown(document,text,t=>copies.push(t));
  assert.equal(rendered.className,"markdown-body");
  assert.ok(nodes.every(n=>["div","h3","ul","li","pre","code","span","button"].includes(n.tag)));
  assert.ok(nodes.every(n=>!Object.hasOwn(n.attributes,"href")&&!Object.hasOwn(n.attributes,"src")));
  nodes.find(n=>n.tag==="button").onclick();assert.deepEqual(copies,[blocks[3].text]);
});
test("unsupported plain or malformed/over-bounded content stays literal, no partial transformation",()=>{
  for(const text of ["ordinary <b>text</b> https://example.invalid","**bold** only","\n```js\nalert(1)","# heading\n".repeat(1025),"# "+ "a".repeat(256*1024),"\n".repeat(8192)])assert.equal(markdownBlocks(text),null);
  assert.equal(markdownBlocks("> a\n1. b\n2. c")[1].start,1);
});
