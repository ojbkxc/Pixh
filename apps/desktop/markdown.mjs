// A deliberately small, bounded display-only Markdown subset. Durable message
// text remains unchanged. No HTML parsing, URL interpretation or network access.
const MAX_TEXT=256*1024,MAX_LINES=8192,MAX_BLOCKS=1024;
export function markdownBlocks(text){
  if(typeof text!=="string"||text.length>MAX_TEXT)return null;
  const lines=text.split("\n");if(lines.length>MAX_LINES)return null;
  const blocks=[];let plain=[],structured=false;
  function flush(){if(plain.length){blocks.push({kind:"text",text:plain.join("\n")});plain=[]}}
  // Unclosed/malformed fences are treated as literal text, not code execution.
  for(let i=0;i<lines.length;i++){
    const line=lines[i],fence=/^```([A-Za-z0-9_+-]{0,24})\r?$/.exec(line);
    if(fence){
      let end=i+1;while(end<lines.length&&!/^```\r?$/.test(lines[end]))end++;
      if(end===lines.length)return null;
      flush();blocks.push({kind:"code",text:lines.slice(i+1,end).join("\n"),language:fence[1]});i=end;structured=true;
    }else{
      const heading=/^(#{1,4})[ \t]+([^\r\n]+)\r?$/.exec(line),quote=/^>[ \t]?([^\r\n]*)\r?$/.exec(line),
        bullet=/^[-*+][ \t]+([^\r\n]+)\r?$/.exec(line),ordered=/^(\d{1,6})\.[ \t]+([^\r\n]+)\r?$/.exec(line);
      if(heading){flush();blocks.push({kind:"heading",level:heading[1].length,text:heading[2]});structured=true}
      else if(quote){flush();blocks.push({kind:"quote",text:quote[1]});structured=true}
      else if(bullet||ordered){
        flush();const kind=bullet?"ul":"ol",last=blocks.at(-1),item=(bullet??ordered).at(-1);
        if(last?.kind===kind)last.items.push(item);else blocks.push({kind,items:[item],...(ordered?{start:Number(ordered[1])}:{})});structured=true;
      }else plain.push(line);
    }
    if(blocks.length>MAX_BLOCKS)return null;
  }
  flush();
  return structured&&blocks.length<=MAX_BLOCKS?blocks:null;
}
export function renderMarkdown(document,text,copy){
  const blocks=markdownBlocks(text);if(!blocks)return null;
  const body=document.createElement("div");body.className="markdown-body";
  const make=(tag,value,cls)=>{const n=document.createElement(tag);if(value!==undefined)n.textContent=value;if(cls)n.className=cls;return n};
  for(const b of blocks){
    if(b.kind==="text")body.append(make("div",b.text,"markdown-plain"));
    else if(b.kind==="heading")body.append(make("h"+(b.level+2),b.text));
    else if(b.kind==="quote")body.append(make("blockquote",b.text));
    else if(b.kind==="code"){
      const panel=make("div",undefined,"markdown-code"),bar=make("div",undefined,"markdown-code-bar"),copyButton=make("button","复制代码","copy-btn");
      copyButton.type="button";copyButton.setAttribute("aria-label","复制代码");
      copyButton.onclick=()=>copy(b.text,copyButton);
      bar.append(make("span",b.language||"代码"),copyButton);
      const pre=make("pre"),code=make("code",b.text);pre.append(code);panel.append(bar,pre);body.append(panel);
    }else{
      const list=make(b.kind);
      if(b.kind==="ol")list.start=b.start;
      for(const item of b.items)list.append(make("li",item));
      body.append(list);
    }
  }
  return body;
}
