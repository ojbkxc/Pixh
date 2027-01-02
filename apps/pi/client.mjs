const token = location.hash.slice(1);
history.replaceState(null,"","/");
const $ = id => document.getElementById(id);
const draft = $("draft"), send = $("send"), stop = $("stop"), messages = $("messages");
let state, last, waiting = false, note = "";
function update(){
  send.disabled = waiting || !state?.model || state.pending || state.busy || !draft.value.trim();
  stop.disabled = waiting || !state?.busy || state.pending;
  $("status").textContent = waiting || state?.pending ? "请在 pi 终端确认" : note ||
    (state?.busy ? "pi 正在运行…" : state?.model ? "已连接本机 pi" : "请在 pi 中选择模型");
}
async function request(action,text){
  const response = await fetch("/session",{method:"POST",cache:"no-store",redirect:"error",
    headers:{"Content-Type":"application/json",Authorization:"Bearer "+token},
    body:JSON.stringify({action,text,expected:state?.revision})});
  if (!response.ok) throw Error(String(response.status));
  return response.json();
}
function display(data){
  $("model").textContent = [data.provider,data.model].filter(Boolean).join(" / ") || "未选择模型";
  $("tools").textContent = "当前会话工具 · "+data.tools.length;
  $("names").textContent = data.tools.join("、") || "工具已关闭";
  const rows = data.partial ? [...data.rows,{label:"pi · 正在生成",text:data.partial}] : data.rows;
  const key = JSON.stringify(rows);
  if (key === last) return;
  const main = messages.parentElement;
  const follow = !last || main.scrollHeight-main.clientHeight-main.scrollTop < 80;
  last = key;
  messages.replaceChildren();
  if (!rows.length) messages.append(Object.assign(document.createElement("h2"),{textContent:"想和 pi 一起做什么？"}));
  for (const row of rows){
    const item = document.createElement("article");
    if (row.label === "你") item.className = "mine";
    for(const [tag,textContent] of [["b",row.label],["p",row.text]])
      item.append(Object.assign(document.createElement(tag),{textContent}));
    messages.append(item);
  }
  if (follow) main.scrollTop = main.scrollHeight;
}
let epoch = 0;
async function refresh(){
  if (waiting) return;
  const id = ++epoch;
  try {
    const data = await request("read");
    if (id !== epoch) return;
    state = data;
    display(data);
    update();
  } catch {
    if (id !== epoch) return;
    state = null;
    update();
    $("status").textContent = "连接已断开。请在 pi 中重新运行 /pixh 并打开新链接。";
  }
}
async function submit(action){
  if (waiting || $(action).disabled) return;
  const text = action === "send" ? draft.value : undefined;
  waiting = true;
  epoch++;
  update();
  try {
    const result = await request(action,text);
    if (!result.accepted) throw Error();
    if (action === "send" && draft.value === text) draft.value = "";
    note = "";
  } catch (error) {
    note = error.message === "403" ? "未批准操作。" : error.message === "409" ?
      "会话状态已变化，请重新核对。" : "操作未确认，请在 pi 中核对结果。";
  } finally {
    state = null;
    waiting = false;
    update();
    await refresh();
  }
}
draft.oninput = () => {note = ""; update()};
draft.onkeydown = e => {
  if (e.key === "Enter" && !e.isComposing && (e.ctrlKey || e.metaKey)){
    e.preventDefault();
    if (!e.repeat) submit("send");
  }
};
document.querySelector("form").onsubmit = e => {e.preventDefault(); submit("send")};
stop.onclick = () => submit("stop");
async function poll(){
  await refresh();
  setTimeout(poll,document.hidden ? 5000 : state?.busy ? 350 : 1100);
}
if (/^[a-f0-9]{64}$/.test(token)) poll();
else $("status").textContent = "请通过 pi 的 /pixh 命令打开私密链接。";
