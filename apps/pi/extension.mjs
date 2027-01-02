// Loaded explicitly by the installed pi CLI. No SDK copy, credentials or
// arbitrary RPC forwarding. A capability URL lasts only for this session.
import {createServer} from "node:http";
import {randomBytes} from "node:crypto";
import {readFile} from "node:fs/promises";

const nonce = () => randomBytes(32).toString("hex");
const assets = new Map([
  ["/", ["./index.html","text/html"]],
  ["/client.mjs", ["./client.mjs","text/javascript"]],
  ["/style.css", ["./style.css","text/css"]],
  ["/pixh.png", ["../desktop/pixh.png","image/png"]],
]);
const safe = value => typeof value === "string" ? value.slice(0,160) : "";
function history(manager) {
  const rows = [];
  let left = 64000;
  for (const entry of manager.getBranch().slice(-120).reverse()) {
    const m = entry.message;
    let label, text;
    if (entry.type === "compaction" || entry.type === "branch_summary") {
      label = "摘要";
      text = entry.summary;
    } else if (entry.type === "message" && ["user","assistant","toolResult"].includes(m?.role)) {
      label = m.role === "user" ? "你" : m.role === "assistant" ? "pi" :
        (m.isError ? "工具失败 · " : "工具完成 · ") + safe(m.toolName);
      // Tool payloads, reasoning, media, extension data and arguments stay in pi.
      text = m.role === "toolResult" ? "详情请在 pi 终端查看" :
        typeof m.content === "string" ? m.content :
        Array.isArray(m.content) ? m.content.slice(0,128).map(block =>
          block?.type === "text" ? block.text?.slice(0,16000) :
          block?.type === "toolCall" ? "调用工具 · " + safe(block.name) : "").filter(Boolean).join("\n") : "";
      if (!text && m.stopReason === "error") text = "请求失败，请查看 pi 终端。";
      if (!text && m.stopReason === "aborted") text = "已停止生成。";
    }
    if (typeof text !== "string" || !text) continue;
    rows.push({label,text:text.length > left ? text.slice(0,left)+"…" : text});
    left -= text.length;
    if (left <= 0) break;
  }
  return rows.reverse();
}

export async function openPixh(pi,ctx) {
  const secret = nonce(), session = ctx.sessionManager.getSessionId();
  let origin, closed = false, pending = false, revision = nonce(), previous;
  let partial = "";
  const snapshot = () => {
    const model = ctx.model;
    const scope = {session:ctx.sessionManager.getSessionId(),leaf:ctx.sessionManager.getLeafId(),
      provider:model?.provider,model:model?.id,tools:pi.getActiveTools().slice().sort(),
      busy:!ctx.isIdle() || ctx.hasPendingMessages()};
    const key = JSON.stringify(scope);
    if (key !== previous) { previous = key; revision = nonce(); }
    return {...scope,revision};
  };
  const server = createServer(async (req,res) => {
    res.setHeader("Content-Security-Policy","default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'none'");
    res.setHeader("Cache-Control","no-store");
    res.setHeader("Referrer-Policy","no-referrer");
    res.setHeader("X-Content-Type-Options","nosniff");
    const reply = (status,data={}) => {
      const body = JSON.stringify(data);
      res.writeHead(status,{"Content-Type":"application/json","Content-Length":Buffer.byteLength(body)});
      res.end(body);
    };
    try {
      if (closed || "http://"+req.headers.host !== origin) return reply(403);
      if (req.method === "GET" && req.url === "/pixh/proof") {
        res.writeHead(200,{"Content-Type":"text/plain","Content-Length":16});
        return res.end(secret.slice(0,16));
      }
      if (req.method === "GET" && assets.has(req.url)) {
        const [path,mime] = assets.get(req.url);
        const raw = await readFile(new URL(path,import.meta.url));
        res.writeHead(200,{"Content-Type":mime});
        return res.end(raw);
      }
      if (req.method !== "POST" || req.url !== "/session" || req.headers.origin !== origin ||
          req.headers.authorization !== "Bearer "+secret || req.headers["content-type"] !== "application/json")
        return reply(403);
      let raw = "";
      req.setEncoding("utf8");
      for await (const chunk of req) {
        raw += chunk;
        if (raw.length > 16000) return reply(413);
      }
      const {action,text,expected} = JSON.parse(raw);
      const current = snapshot();
      if (closed || current.session !== session) return reply(409);
      if (action === "read") return reply(200,{revision:current.revision,model:safe(current.model),
        provider:safe(current.provider),busy:current.busy,pending,tools:current.tools.map(safe),
        rows:history(ctx.sessionManager),partial:ctx.isIdle() ? "" : partial});
      if (pending || current.revision !== expected) return reply(409);
      const stop = action === "stop";
      if (stop ? ctx.isIdle() : action !== "send" || current.busy || !current.model ||
          typeof text !== "string" || !text.trim() || text.length > 4000 ||
          /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(text))
        return reply(400);
      pending = true;
      try {
        const approved = await ctx.ui.confirm(stop ? "Pixh · 停止当前任务？" : "Pixh · 发送到当前 pi 会话？",
          stop ? "将中止 pi 当前正在执行的操作。" : JSON.stringify({
            provider:current.provider,model:current.model,tools:current.tools,message:text
          },null,2));
        if (!approved) return reply(403);
        if (closed || res.destroyed || snapshot().revision !== expected) return reply(409);
        revision = nonce();
        if (stop) ctx.abort();
        else pi.sendUserMessage([{type:"text",text}],{expandPromptTemplates:false});
        return reply(200,{accepted:true});
      } finally { pending = false; }
    } catch { return reply(400); }
  });
  await new Promise((resolve,reject) => {
    server.once("error",reject);
    server.listen(0,"127.0.0.1",resolve);
  });
  origin = "http://127.0.0.1:"+server.address().port;
  return {url:origin+"/#"+secret,
    resetTurn(){
      partial = "";
      revision = nonce();
    },
    message(event){
      const delta = event.assistantMessageEvent;
      if (event.message?.role !== "assistant" || delta?.type !== "text_delta" ||
          typeof delta.delta !== "string" || ctx.sessionManager.getSessionId() !== session) return;
      partial = (partial + delta.delta).slice(-16000);
    },
    close(){
    closed = true;
    server.close();
    server.closeAllConnections();
  }};
}

export default function pixh(pi) {
  let current, generation = 0;
  const close = () => { generation++; current?.close(); current = undefined; };
  for (const event of ["agent_start","agent_end","message_start","message_end","session_tree"])
    pi.on(event,()=>current?.resetTurn());
  pi.on("message_update",event=>current?.message(event));
  pi.on("session_shutdown",close);
  pi.on("session_start",close);
  pi.registerCommand("pixh",{
    description:"打开 Pixh 本机工作台，使用 /pixh close 关闭",
    handler:async (args,ctx) => {
      close();
      if (args.trim() === "close") return;
      if (!ctx.hasUI) throw Error("Pixh requires interactive pi");
      const id = generation;
      const next = await openPixh(pi,ctx);
      if (id !== generation) return next.close();
      current = next;
      ctx.ui.notify("Pixh 本机私密链接，请勿分享\n"+current.url,"info");
    },
  });
}
