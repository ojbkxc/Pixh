import { createBridge, cancellationAllowed, queueAllowed, workspaceManagementAllowed, workspaceTitle, selectAllowed, transcriptScope, transcriptText, transcriptTextBytes, teamCatalogScope, teamCatalogIndex, teamEditPayload, activeModelProfile, providerCredentialIssue, providerInputIssue } from "./bridge.mjs";
import {
  validateWorkspace,
  createWorkspace,
  readLocal,
  writeLocal,
  addConversation,
  selectConversation,
  renameConversation,
  forkConversation,
  deleteConversation,
  filterConversations,
  toggleConversationPin,
  appendLocalNote,
  addTask,
  setTaskStatus,
  deleteTask,
  changeTheme,
  TASK_STATES,
} from "./state.mjs";

const $ = (id) => document.getElementById(id);
const key = "pixh.local-workspace.v1";

let state = createWorkspace();
let view = "chat";
let viewTouched = false;
let readable = true;
let searchQuery = "";
const bridge = createBridge(window.pixhHost ?? window.__TAURI__?.core);
let snapshot = null;
let bridgeBusy = false;
let bridgeUncertain = false;
let nativeFocus = null;
let workspaceTitleDraft = "";
let workspaceChoice = null;
let transcriptView, teamCatalogView, providerView, purgeView;
let providers; // undefined: not read; null: unavailable; otherwise validated native metadata
async function readProviders(s=snapshot){
  if(!s?.capabilities?.modelSetup){providers=null;return providers}
  try{providers=await bridge.providerProfiles(s)}
  catch{providers=null}
  return providers;
}

let noticeTimer;
const notify = (message) => {
  clearTimeout(noticeTimer);
  $("notice").textContent = message;
  if (message === "已保存到本地。" || message === "已复制消息内容。") {
    noticeTimer = setTimeout(() => { $("notice").textContent = ""; }, 2200);
  }
};

try {
  state = readLocal(localStorage, key);
} catch {
  readable = false;
  notify("本地工作区无法读取。为保护原始记录，本次更改仅保留在内存，不会覆盖原始数据。");
}

// Keep unsent local notes in memory only, separate from native transcripts.
const noteDrafts = new Map();
function switchConversation(next) {
  const previous = state.active;
  const input = $("prompt");
  const {value, selectionStart, selectionEnd} = input;
  if (!commit(next)) return false;
  if (previous !== state.active && previous !== null) {
    if (value) noteDrafts.set(previous, {value, selectionStart, selectionEnd});
    else noteDrafts.delete(previous);
    const restored = noteDrafts.get(state.active);
    input.value = restored?.value ?? "";
    if (restored) input.setSelectionRange(restored.selectionStart, restored.selectionEnd);
    noteDrafts.delete(state.active);
    resizePrompt();
  }
  return true;
}

function commit(next) {
  // Persistence and presentation have different completion boundaries. Once
  // the local state is accepted, a render/notice failure must not invite a resend.
  const report = message => {
    try { notify(message); } catch { /* Notification failure does not change the commit result. */ }
  };
  try {
    validateWorkspace(next);
    if (readable) writeLocal(localStorage, key, next);
  } catch {
    report("保存失败，未改变原有记录。请释放浏览器空间或导出。");
    return false;
  }
  state = next;
  try {
    render();
  } catch {
    report(readable
      ? "已保存到本地，但界面刷新失败。请重新打开工作区核对，不要重复提交。"
      : "仅在内存中修改，界面刷新失败，尚未持久化。请先导出，不要重复提交。");
    return true;
  }
  report(readable ? "已保存到本地。" : "仅在内存中修改，尚未持久化。");
  return true;
}

function el(tag, content, cls) {
  const n = document.createElement(tag);
  if (content !== undefined) n.textContent = content;
  if (cls) n.className = cls;
  return n;
}

function copyMessageText(text, button) {
  const write = navigator.clipboard?.writeText;
  if (typeof write !== "function") {
    notify("当前环境无法访问剪贴板。");
    return;
  }
  Promise.resolve()
    .then(() => write.call(navigator.clipboard, text))
    .then(() => {
      button.textContent = "已复制";
      notify("已复制消息内容。");
      setTimeout(() => {
        if (button.isConnected) button.textContent = "复制";
      }, 1500);
    })
    .catch(() => {
      notify("当前环境无法访问剪贴板。");
    });
}

function insertQuote(input, text, nativeBody) {
  // Preserve selected draft text, and keep the caret after the quoted block.
  const offset = input.selectionEnd;
  const before = input.value.slice(0, offset);
  const after = input.value.slice(offset);
  const spacing = !before || before.endsWith("\n\n") ? "" : before.endsWith("\n") ? "\n" : "\n\n";
  const block = spacing + "> " + text.replace(/\r\n?|\n/g, "\n> ") + "\n\n";
  const next = before + block + after;
  if (nativeBody !== undefined) {
    try { transcriptText(next, nativeBody); }
    catch { return notify("引用后超出工作区消息限制，请缩短草稿或选择较短的片段。"); }
  } else if (next.length > input.maxLength) {
    return notify("引用后超出字数上限，请缩短草稿或选择较短的片段。");
  }
  input.focus();
  input.setRangeText(block, offset, offset, "end");
  input.dispatchEvent(new Event("input", {bubbles: true}));
}

function appendMessageMeta(article, label, text, onQuote) {
  // Keep article.firstChild as the raw message text node and keep <small> text
  // exact so native transcript observers match without DOM drift.
  const meta = el("div", undefined, "message-meta");
  const copy = el("button", "复制", "copy-btn");
  copy.type = "button";
  copy.setAttribute("aria-label", "复制消息");
  copy.onclick = () => copyMessageText(text, copy);
  const quote = el("button", "引用", "copy-btn quote-btn");
  quote.type = "button";
  quote.title = "引用选中的文字或整条消息到输入框";
  // Keep a mouse selection intact until the click reads it.
  quote.onmousedown = event => event.preventDefault();
  quote.onclick = () => {
    if (!article.isConnected) return;
    const selection = window.getSelection();
    const node = article.firstChild;
    const selectedHere = selection && !selection.isCollapsed &&
      selection.anchorNode === node && selection.focusNode === node;
    onQuote(selectedHere ? selection.toString() : text);
  };
  meta.append(el("small", label), copy, quote);
  article.append(meta);
}

const narrow = matchMedia("(max-width:720px)");
let collapsed = false;
function navOpen() {
  return narrow.matches && $("sidebar").hasAttribute("data-open");
}

function setNav(open, restoreFocus = true) {
  const drawer = narrow.matches && open;
  const sidebar = $("sidebar");
  if (!narrow.matches) collapsed = !open;
  sidebar.toggleAttribute("data-open", drawer);
  sidebar.toggleAttribute("data-collapsed", !narrow.matches && !open);
  if (drawer) {
    sidebar.setAttribute("role", "dialog");
    sidebar.setAttribute("aria-modal", "true");
  } else {
    sidebar.removeAttribute("role");
    sidebar.removeAttribute("aria-modal");
  }
  $("main").inert = drawer;
  $("open-nav").setAttribute("aria-expanded", String(open));
  if (restoreFocus) $(open ? "new-chat" : "open-nav").focus();
}

function closeNav(restore = true) {
  if (navOpen()) setNav(false, restore);
}

narrow.addEventListener("change", () => {
  const focusedNav = $("sidebar").contains(document.activeElement) || document.activeElement === $("open-nav");
  setNav(!narrow.matches && !collapsed, focusedNav);
});
setNav(!narrow.matches, false);

function trapNav(e) {
  if (!navOpen()) return;
  if (e.key === "Escape") {
    e.preventDefault();
    closeNav();
    return;
  }
  if (e.key !== "Tab") return;
  const focusable = [
    ...$("sidebar").querySelectorAll("button:not(:disabled), input:not(:disabled)"),
  ].filter((node) => node.getClientRects().length > 0);
  const first = focusable[0];
  const last = focusable.at(-1);
  if (!first) return;
  if (e.shiftKey && (document.activeElement === first || !$("sidebar").contains(document.activeElement))) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && (document.activeElement === last || !$("sidebar").contains(document.activeElement))) {
    e.preventDefault();
    first.focus();
  }
}

// Search just the rendered message bodies. The native reader owns pagination,
// and neither its raw text nodes nor their metadata should be rewritten.
function setupMessageFind() {
  const panel = $("message-find"), toggle = $("find-toggle"), input = $("find-query");
  const prev = $("find-prev"), next = $("find-next"), count = $("find-count");
  let list, scope, first, restoreFocus;
  let hits = [], index = 0;

  function jump(position) {
    CSS.highlights?.delete("pixh-find");
    prev.disabled = next.disabled = hits.length < 2;
    if (!hits.length) {
      count.textContent = input.value.trim() ? "0 / 0" : "";
      return;
    }
    index = (position + hits.length) % hits.length;
    count.textContent = (index + 1) + " / " + hits.length;
    const {node, start, length} = hits[index];
    const range = document.createRange();
    range.setStart(node, start);
    range.setEnd(node, start + length);
    if (CSS.highlights) CSS.highlights.set("pixh-find", new Highlight(range));
    // A single message can be much taller than its scroll area.
    list.scrollIntoView({block: "nearest"});
    const rect = range.getBoundingClientRect();
    list.scrollTop += rect.top - list.getBoundingClientRect().top + (rect.height - list.clientHeight) / 2;
  }

  function search(position = 0) {
    hits = [];
    const query = input.value.trim();
    if (query) {
      const pattern = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "iu");
      for (const item of list.children) {
        const node = item.firstChild;
        if (node?.nodeType !== Node.TEXT_NODE) continue;
        const start = node.data.search(pattern);
        if (start !== -1) hits.push({node, start, length: query.length});
      }
    }
    jump(Math.min(position, hits.length - 1));
  }

  function open() {
    if (panel.hidden) restoreFocus = document.activeElement;
    viewTouched = true;
    panel.hidden = false;
    toggle.setAttribute("aria-expanded", "true");
    input.focus();
    input.select();
  }
  function close(restore = false) {
    panel.hidden = true;
    toggle.setAttribute("aria-expanded", "false");
    input.value = "";
    search();
    if (restore) (restoreFocus?.isConnected && restoreFocus !== document.body ? restoreFocus : toggle).focus();
    restoreFocus = null;
  }
  toggle.onclick = () => panel.hidden ? open() : close(true);
  $("find-close").onclick = () => close(true);
  input.oninput = () => search();
  prev.onclick = () => jump(index - 1);
  next.onclick = () => jump(index + 1);
  panel.onkeydown = e => {
    if (e.isComposing) return;
    if (e.key === "Escape") {
      e.preventDefault();
      close(true);
    } else if (e.target === input && e.key === "Enter") {
      e.preventDefault();
      jump(index + (e.shiftKey ? -1 : 1));
    }
  };
  document.addEventListener("keydown", e => {
    if (toggle.hidden || navOpen() || e.defaultPrevented || e.isComposing || e.altKey || e.shiftKey) return;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
      e.preventDefault();
      open();
    }
  });
  $("history-search").addEventListener("focus", () => { if (!panel.hidden) close(); });

  return () => {
    const native = view === "native-chat" ? transcriptScope(snapshot) : null;
    const current = native ? "native:" + native.id + ":" + native.workspaceEpoch
      : view === "chat" ? "local:" + state.active : null;
    list = native ? $("transcript-entries") : view === "chat" ? $("messages") : null;
    toggle.hidden = !list?.childElementCount;
    if (!panel.hidden) {
      if (scope !== current || toggle.hidden) close();
      else if (first !== list.firstElementChild) search(index);
    }
    scope = current;
    first = list?.firstElementChild;
  };
}
const syncMessageFind = setupMessageFind();

function updateNavigationLabels(){
  const native=snapshot?.capabilities?.modelSetup===true;
  $("chat-label").textContent = native ? "本地笔记" : "对话";
  $("native-label").textContent = native ? "对话" : "工作区对话";
  $("new-label").textContent = native ? "新建笔记" : "新对话";
  $("history-label").textContent = native ? "笔记历史" : "对话历史";
  $("search-label").textContent = $("history-search").placeholder = native ? "搜索笔记" : "搜索对话";
  $("history-label").hidden = !state.conversations.length && !searchQuery.trim();
  const empty = $("history").querySelector(".history-empty");
  if (empty) {
    empty.textContent = native ? "没有匹配的笔记。" : "没有匹配的对话。";
  }
  $("heading").textContent={chat:native?"本地笔记":"对话","native-chat":native?"对话":"工作区对话",team:"团队任务",settings:"设置"}[view];
}
function show(next, focus = true) {
  if(focus)viewTouched=true;
  view = next;
  for (const b of document.querySelectorAll("[data-view]")) {
    if (b.getAttribute("data-view") === next) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  }
  for (const p of document.querySelectorAll("[data-panel]")) {
    p.hidden = p.id !== next;
  }
  if (next === "chat") resizePrompt();
  updateNavigationLabels();
  closeNav(false);
  transcriptView?.update();
  syncMessageFind();
  teamCatalogView?.update();
  providerView?.update();
  purgeView?.update();
  if(next==="settings"&&bridge&&providers===undefined&&!bridgeBusy)providerView?.refresh();
  if(next==="settings"&&bridge&&!bridgeBusy)purgeView?.refresh();
  if (focus) $("main").focus();
}

function resolvedTheme(theme) {
  if (theme === "light" || theme === "dark") return theme;
  return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

function editHistoryTitle(row, conversation, opener) {
  const previous = [...row.children];
  const form = el("form", undefined, "history-editor");
  const field = el("input");
  field.maxLength = 80;
  field.value = conversation.title;
  field.setAttribute("aria-label", "新标题");
  const save = el("button", "✓", "history-action");
  save.type = "submit";
  save.setAttribute("aria-label", "保存标题");
  const cancel = el("button", "×", "history-action");
  cancel.type = "button";
  cancel.setAttribute("aria-label", "取消重命名");
  cancel.onclick = () => {
    row.replaceChildren(...previous);
    opener.focus();
  };
  form.onkeydown = (event) => {
    if (event.key === "Escape" && !event.isComposing) {
      event.preventDefault();
      event.stopPropagation();
      cancel.click();
    }
  };
  field.oninput = () => { save.disabled = !field.value.trim(); };
  form.onsubmit = (event) => {
    event.preventDefault();
    if (!field.value.trim()) return;
    if (field.value.trim() === conversation.title) return cancel.click();
    if (!commit(renameConversation(state, conversation.id, field.value))) {
      field.focus();
      return;
    }
    focusHistoryRow(conversation.id, ".history-select");
  };
  form.append(field, save, cancel);
  row.replaceChildren(form);
  field.focus();
  field.select();
}

function focusHistoryRow(id, selector) {
  const row = [...$("history").children].find(li => li.dataset.conversation === id);
  (row?.querySelector(selector) ?? $("history-search")).focus();
}

function renderHistory() {
  const history = $("history");
  history.replaceChildren();
  const visible = filterConversations(state.conversations, searchQuery);
  if (!visible.length) {
    if (searchQuery.trim()) history.append(el("li", undefined, "history-empty"));
  } else {
    const titleCounts = new Map();
    for (const c of visible) titleCounts.set(c.title, (titleCounts.get(c.title) ?? 0) + 1);
    const titleSeen = new Map();
    for (const [index, c] of visible.entries()) {
      const ordinal = (titleSeen.get(c.title) ?? 0) + 1;
      titleSeen.set(c.title, ordinal);
      const accessibleTitle = titleCounts.get(c.title) > 1
        ? c.title + "（同名对话 " + ordinal + "/" + titleCounts.get(c.title) + "）"
        : c.title;
      const li = el("li", undefined, "history-row");
      li.dataset.conversation = c.id;
      if (c.id === state.active) li.dataset.active = "true";

      const openBtn = el("button", c.title, "history-select");
      openBtn.type = "button";
      openBtn.setAttribute("aria-label", "打开对话 " + accessibleTitle);
      if (c.id === state.active) openBtn.setAttribute("aria-current", "true");
      openBtn.onclick = () => {
        if (switchConversation(selectConversation(state, c.id))) show("chat");
      };

      const pin = el("button", c.pinned ? "★" : "☆", "history-action history-pin");
      pin.type = "button";
      pin.title = c.pinned ? "取消置顶" : "置顶";
      pin.setAttribute("aria-label", "置顶对话 " + accessibleTitle);
      pin.setAttribute("aria-pressed", String(!!c.pinned));
      pin.onclick = () => {
        if (commit(toggleConversationPin(state, c.id))) focusHistoryRow(c.id, ".history-pin");
      };

      const rename = el("button", "✎", "history-action history-rename");
      rename.type = "button";
      rename.title = "重命名";
      rename.setAttribute("aria-label", "重命名对话 " + accessibleTitle);
      rename.onclick = () => editHistoryTitle(li, c, rename);

      const delBtn = el("button", "×", "history-action history-delete");
      delBtn.type = "button";
      delBtn.setAttribute("aria-label", "删除对话 " + accessibleTitle);
      delBtn.title = "删除对话";
      delBtn.onclick = () => {
        if (!switchConversation(deleteConversation(state, c.id))) return;
        noteDrafts.delete(c.id);
        // The original focused button was removed. Keep keyboard navigation
        // inside the history list, or return to search when no rows remain.
        const remaining = history.querySelectorAll(".history-select");
        const next = remaining[Math.min(index, remaining.length - 1)];
        (next ?? $("history-search")).focus();
      };

      li.append(openBtn, pin, rename, delBtn);
      history.append(li);
    }
  }
}

function render() {
  renderHistory();
  const conversation = state.conversations.find((c) => c.id === state.active);
  const messages = $("messages");
  messages.replaceChildren();
  const isEmpty = !conversation?.messages.length;
  $("chat").dataset.empty = isEmpty ? "true" : "false";

  if (!isEmpty) {
    for (const [index, m] of conversation.messages.entries()) {
      const item = el("article", m.text, "message");
      appendMessageMeta(item, "我的记录 · 未发送给模型", m.text, text => {
        if (view === "chat") insertQuote($("prompt"), text);
      });
      const fork = el("button", "分支", "copy-btn");
      fork.type = "button";
      fork.title = "复制到这条消息为止的记录，建立独立对话";
      fork.setAttribute("aria-label", "从第 " + (index + 1) + " 条消息创建分支");
      fork.onclick = () => {
        if (!switchConversation(forkConversation(state, m.id))) return;
        // The search may only match a later message in the original.
        if (searchQuery) {
          $("history-search").value = "";
          $("history-search").dispatchEvent(new Event("input"));
        }
        $("prompt").focus();
        messages.lastElementChild?.scrollIntoView({block: "nearest"});
      };
      item.querySelector(".message-meta").append(fork);
      messages.append(item);
    }
  }

  const list = $("task-list");
  list.replaceChildren();
  const completed = state.tasks.filter(task => task.status === "done").length;
  $("task-progress").textContent = state.tasks.length ? "已完成 " + completed + " / " + state.tasks.length : "";
  if (!state.tasks.length) {
    list.append(el("p", "暂无任务", "section-hint"));
  }
  const taskLabels = state.tasks.map((t) => t.title + " · " + (t.owner || "未分配"));
  const taskCounts = new Map();
  for (const label of taskLabels) taskCounts.set(label, (taskCounts.get(label) ?? 0) + 1);
  const taskSeen = new Map();
  for (const [index, t] of state.tasks.entries()) {
    const baseLabel = taskLabels[index];
    const ordinal = (taskSeen.get(baseLabel) ?? 0) + 1;
    taskSeen.set(baseLabel, ordinal);
    const accessibleLabel = taskCounts.get(baseLabel) > 1
      ? baseLabel + "（同名任务 " + ordinal + "/" + taskCounts.get(baseLabel) + "）"
      : baseLabel;
    const card = el("article", undefined, "task");
    card.dataset.status = t.status;
    const desc = el("div");
    desc.append(el("strong", t.title), el("p", t.owner || "未分配负责人"));
    const select = el("select");
    select.dataset.taskId = t.id;
    select.setAttribute("aria-label", "任务状态：" + accessibleLabel);
    for (const status of TASK_STATES) {
      const o = el("option", { todo: "待办", doing: "进行中", done: "已完成" }[status]);
      o.value = status;
      select.append(o);
    }
    select.value = t.status;
    select.onchange = () => {
      const old = t.status;
      if (!commit(setTaskStatus(state, t.id, select.value))) select.value = old;
      else [...list.querySelectorAll("select")].find((x) => x.dataset.taskId === t.id)?.focus();
    };
    const delBtn = el("button", "删除", "task-delete");
    delBtn.type = "button";
    delBtn.setAttribute("aria-label", "删除任务：" + accessibleLabel);
    delBtn.onclick = () => {
      if (!commit(deleteTask(state, t.id))) return;
      const remaining = list.querySelectorAll(".task-delete");
      const next = remaining[Math.min(index, remaining.length - 1)];
      (next ?? $("task-title")).focus();
    };
    const controls = el("div", undefined, "task-controls");
    controls.append(select, delBtn);
    card.append(desc, controls);
    list.append(card);
  }

  document.documentElement.dataset.theme = state.theme;
  $("theme").value = state.theme;
  updateThemeToggle();
  renderNative();
}

function updateThemeToggle() {
  const activeMode = resolvedTheme(state.theme);
  document.documentElement.dataset.appearance = activeMode;
  $("theme-toggle").setAttribute(
    "aria-label",
    activeMode === "dark" ? "切换到浅色外观" : "切换到深色外观"
  );
  $("theme-toggle").title = activeMode === "dark" ? "切换到浅色外观" : "切换到深色外观";
}
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", updateThemeToggle);

function renderNative(){
  updateNavigationLabels();
  transcriptView?.update();
  syncMessageFind();
  teamCatalogView?.update();
  providerView?.update();
  purgeView?.update();
  const panel=$("native-teams"),hadFocus=panel.contains(document.activeElement);
  if(hadFocus&&document.activeElement.dataset.nativeAction)nativeFocus=document.activeElement.dataset.nativeAction;
  panel.replaceChildren();panel.setAttribute("aria-busy",String(bridgeBusy));
  panel.append(el("p",!bridge?"请在 Pixh 桌面端管理工作区和团队运行。":bridgeBusy?"正在等待原生服务…":bridgeUncertain?"上一操作结果不确定。请刷新状态，系统不会自动重试。":!snapshot?"尚未取得有效原生状态。":snapshot.capabilities.teams?(snapshot.capabilities.runtime?"原生状态已读取。":"原生任务队列可用；尚未连接执行运行时。"):"服务未提供团队执行能力。"));
  if(!bridge)return;
  function action(label,key,enabled,handler){const b=el("button",label);b.dataset.nativeAction=key;b.type="button";b.disabled=!enabled||bridgeBusy;b.onclick=handler;return b}
  const controls=el("div",undefined,"native-controls");
  const refresh=action("刷新原生状态","refresh",true,refreshNative);controls.append(refresh);
  if(snapshot){
    const target=snapshot.workspaces.find(w=>w.id===snapshot.selectedWorkspaceId);
    if(target)controls.append(el("p","当前工作区："+target.title+" · #"+target.id));
    controls.append(action("加入原生任务队列","queue",!bridgeUncertain&&queueAllowed(snapshot),()=>mutateNative("queue")));
  }
  panel.append(controls);
  if(snapshot)renderWorkspaceControls(panel,snapshot);
  if(snapshot)for(const r of snapshot.runs){
    const card=el("article",undefined,"task"),info=el("div");info.append(el("strong",snapshot.workspaces.find(w=>w.id===r.workspaceId)?.title??""),el("p","运行 #"+r.id+" · "+({queued:"排队中","dispatch-uncertain":"调度结果不确定",running:"运行中",stopping:"正在停止",closed:"已关闭"}[r.phase])+" · "+({none:"无结果",unreviewed:"待审核",accepted:"已接受",rejected:"已拒绝"}[r.resultState])));
    const button=action(r.cancelRequested?"已请求取消":"请求取消","cancel:"+r.id,!bridgeUncertain&&cancellationAllowed(snapshot,r),()=>mutateNative("cancel",r.id));button.setAttribute("aria-label",(r.cancelRequested?"已请求取消":"请求取消")+" · 运行 #"+r.id);
    card.append(info,button);panel.append(card);
  }
  // A rerender must not move keyboard focus out of the native panel when it
  // was there, or steal it after the person has navigated elsewhere.
  if(hadFocus){
    const target=[...panel.querySelectorAll("[data-native-action]")].find(b=>b.dataset.nativeAction===nativeFocus&&!b.disabled);
    if(target)target.focus();else if(!refresh.disabled)refresh.focus();else panel.focus();
  }
}
function renderWorkspaceControls(panel,s){
  const area=el("div",undefined,"native-workspaces");
  area.append(el("h3","原生工作区"));
  if(!workspaceManagementAllowed(s)){
    area.append(el("p","服务未提供原生工作区管理能力。"));panel.append(area);return;
  }
  const locked=bridgeBusy||bridgeUncertain;
  const choose=el("select");choose.id="native-workspace-choice";choose.dataset.nativeAction="workspace-choice";choose.disabled=locked;
  const placeholder=el("option","请选择工作区");placeholder.value="";choose.append(placeholder);
  for(const w of s.workspaces){const option=el("option",w.title+" · #"+w.id);option.value=w.id;choose.append(option)}
  if(!s.workspaces.some(w=>w.id===workspaceChoice))workspaceChoice=s.selectedWorkspaceId;
  choose.value=workspaceChoice??"";
  const pickLabel=el("label","选择目标工作区");pickLabel.htmlFor=choose.id;area.append(pickLabel,choose);
  const pick=el("button","切换原生工作区");pick.type="button";pick.dataset.nativeAction="workspace-select";pick.disabled=locked||!selectAllowed(s,workspaceChoice);
  choose.onchange=()=>{workspaceChoice=choose.value||null;pick.disabled=locked||!selectAllowed(s,workspaceChoice)};
  pick.onclick=()=>{if(!snapshot||!selectAllowed(snapshot,workspaceChoice))return;const target=workspaceChoice;return nativeOperation(()=>bridge.selectWorkspace(snapshot,target),{mutation:true,label:"切换工作区",afterSuccess:()=>{workspaceChoice=snapshot.selectedWorkspaceId}})};
  area.append(pick);
  const form=el("form",undefined,"native-workspace-create");
  const field=el("input");field.id="native-workspace-title";field.dataset.nativeAction="workspace-title";field.maxLength=256;field.required=true;field.value=workspaceTitleDraft;field.disabled=locked;
  const label=el("label","新工作区名称");label.htmlFor=field.id;
  const submit=el("button","创建原生工作区");submit.type="submit";submit.dataset.nativeAction="workspace-create";
  const update=()=>{workspaceTitleDraft=field.value;try{workspaceTitle(workspaceTitleDraft);submit.disabled=locked}catch{submit.disabled=true}};
  field.oninput=update;update();form.append(label,field,submit);
  form.onsubmit=e=>{e.preventDefault();if(!snapshot||locked||!workspaceManagementAllowed(snapshot)||bridgeBusy||bridgeUncertain)return;let title;try{title=workspaceTitle(workspaceTitleDraft)}catch{notify("请输入有效的工作区名称。");return}return nativeOperation(()=>bridge.createWorkspace(snapshot,title),{mutation:true,label:"创建工作区",afterSuccess:()=>{workspaceTitleDraft="";workspaceChoice=snapshot.selectedWorkspaceId}})};
  area.append(form);panel.append(area);
}
async function nativeOperation(work,{mutation=false,label="原生状态",afterSuccess}={}){
  if(!bridge||bridgeBusy||(mutation&&bridgeUncertain))return;
  bridgeBusy=true;renderNative();
  try{snapshot=await work();bridgeUncertain=false;afterSuccess?.();$("connection").textContent="原生状态已读取";if(mutation)notify("原生状态已刷新，请以任务状态为准。")}
  catch{if(mutation){bridgeUncertain=true;notify(label+"结果未确认，不自动重试。")}else{snapshot=null;$("connection").textContent="原生状态未确认"}}
  finally{bridgeBusy=false;renderNative()}
}
function mutateNative(kind,id){
  if(!snapshot||bridgeBusy||bridgeUncertain)return;
  if(kind==="queue"&&queueAllowed(snapshot))return nativeOperation(()=>bridge.queue(snapshot),{mutation:true,label:"创建队列任务"});
  const r=snapshot.runs.find(x=>x.id===id);
  if(kind==="cancel"&&r&&cancellationAllowed(snapshot,r))return nativeOperation(()=>bridge.cancel(snapshot,id),{mutation:true,label:"取消"});
}
async function refreshNative(initial=false){
  await nativeOperation(()=>bridge.snapshot());
  // The actual model-enabled workbench is the primary conversation, while
  // preserving browser-only notes and never stealing an in-progress draft.
  if(initial===true&&!viewTouched&&view==="chat"&&!$("prompt").value&&!$("history-search").value&&snapshot?.capabilities?.modelSetup===true){
    show("native-chat",false);
    await transcriptView?.refresh();
  }
}

/** Actual native provider configuration. Browser-local state/export never
 * receives endpoint or credential values. Password inputs are cleared before
 * the native invocation and no secret is read back or logged. */
function createProviderView(){
  const refresh=$("provider-refresh"),enable=$("provider-enable"),controls=$("provider-controls"),
    create=$("provider-create"),activate=$("provider-activate"),choice=$("provider-choice"),
    endpoint=$("provider-endpoint"),model=$("provider-model"),mode=$("provider-mode"),
    keyInput=$("provider-key"),activateKey=$("provider-activate-key");
  let message="",rendered;
  const priorBlockers=()=>snapshot?.capabilities?.modelRecovery===true&&!snapshot.capabilities.runtime&&snapshot.runs.some(r=>r.phase!=="closed");
  const selected=()=>providers?.profiles.find(p=>p.id===choice.value&&p.state==="enabled");
  const locked=()=>bridgeBusy||bridgeUncertain||!providers?.runtimeEnabled||transcriptView?.hasActiveModel();
  function keys(){
    const disabled=locked(),profile=selected();
    keyInput.disabled=disabled||mode.value==="anonymous";
    keyInput.required=mode.value==="bearer-required";
    if(mode.value==="anonymous"||!providers?.runtimeEnabled)keyInput.value="";
    activateKey.disabled=disabled||!profile||profile.mode==="anonymous";
    activateKey.required=profile?.mode==="bearer-required";
    if(!profile||profile.mode==="anonymous"||!providers?.runtimeEnabled)activateKey.value="";
  }
  function update(){
    refresh.disabled=!bridge||bridgeBusy||!!transcriptView?.hasActiveModel();
    enable.hidden=!providers||providers.runtimeEnabled;
    enable.disabled=bridgeBusy||bridgeUncertain||!snapshot||priorBlockers()||!!transcriptView?.hasActiveModel();
    controls.hidden=!providers?.runtimeEnabled;
    $("provider-status").textContent=bridgeBusy?"等待原生服务…":bridgeUncertain?"上一操作结果未确认。请读取配置核对，不要重复创建。":message||(!bridge?"请在 Pixh 桌面端配置模型与请求规则。":providers===undefined?"尚未读取模型配置。":providers===null?"当前原生服务未提供模型配置。":providers.runtimeEnabled?(activeModelProfile(providers)?"原生模型配置已启用。发送前仍需原生确认。":"模型服务已启用，请创建或启用配置。"):priorBlockers()?"仍有未结束的原生任务，请在所属工作区核对后再启用模型服务。":"启用需要原生确认；不会自动发送模型请求。");
    if(rendered!==providers){
      const previous=choice.value;
      const list=$("provider-list");list.replaceChildren();choice.replaceChildren();
      const empty=el("option","请选择模型配置");empty.value="";choice.append(empty);
      for(const p of providers?.profiles??[]){
        if(p.state==="removed")continue;
        const active=p.id===providers.activeProfileId&&p.revision===providers.activeProfileRevision;
        list.append(el("li",p.model+" · #"+p.id+" / v"+p.revision+" · "+(active?"当前配置":p.state==="enabled"?"可启用":"已停用")+" · "+({anonymous:"无需密钥",ready:"已提供密钥",missing:"未提供密钥"}[p.credentialStatus])));
        if(p.state==="enabled"){const o=el("option",p.model+" · #"+p.id);o.value=p.id;choice.append(o)}
      }
      choice.value=providers?.profiles.some(p=>p.id===previous&&p.state==="enabled")?previous:providers?.activeProfileId??"";
      rendered=providers;
    }
    for(const field of [endpoint,model,mode,choice,$("provider-create-submit")])field.disabled=locked();
    $("provider-activate-submit").disabled=locked()||!selected();
    keys();
  }
  async function refreshStatus(){
    if(!bridge||bridgeBusy||transcriptView?.hasActiveModel())return;
    message="";
    return nativeOperation(async()=>{const next=await bridge.snapshot();await readProviders(next);return next});
  }
  async function verifyActivation(receipt){
    const actual=await readProviders(),next=await bridge.snapshot();
    if(!actual)throw Error("provider readback unavailable");
    if(receipt.status==="denied"){message="未批准模型配置，未发送请求。";return next}
    const active=activeModelProfile(actual);
    if(!active||actual.catalogRevision!==receipt.catalogRevision||active.id!==receipt.profileId||active.revision!==receipt.profileRevision)throw Error("provider receipt mismatch");
    message="模型配置已启用，发送前仍需原生确认。";return next;
  }
  refresh.onclick=refreshStatus;
  enable.onclick=()=>{
    if(!snapshot||!providers||providers.runtimeEnabled||bridgeBusy||bridgeUncertain||priorBlockers()||transcriptView?.hasActiveModel())return;
    const before=snapshot,priorBody=providers.transcriptBody;message="";
    return nativeOperation(async()=>{
      const result=await bridge.enableModelRuntime(before);
      const actual=await readProviders(),next=await bridge.snapshot();
      if(!actual||actual.transcriptBody!==result.transcriptBody||next.revision<result.revision||
        (result.status==="enabled"&&(!actual.runtimeEnabled||!next.capabilities.runtime))||
        (result.status==="denied"&&(actual.runtimeEnabled||next.capabilities.runtime||result.transcriptBody!==priorBody)))throw Error("runtime enable readback mismatch");
      message=result.status==="enabled"?"原生模型服务已启用。":"未批准启用模型服务。";return next;
    },{mutation:true,label:"启用模型服务"});
  };
  mode.onchange=keys;
  choice.onchange=()=>{activateKey.value="";update()};
  function reportIssue(issue,password){
    const [field,hint]={
      endpoint:[endpoint,"请输入完整的 HTTPS 地址，使用小写域名并包含接口路径，去掉账号、密码、查询参数和片段。"],
      model:[model,"模型 ID 限 1 至 128 个字符，只能使用英文字母、数字和 . _ : / -。"],
      mode:[mode,"请选择有效的认证方式。"],
      credential:[password,"请重新输入 API Key，限 1 至 8192 个可见 ASCII 字符，不含空格。"],
    }[issue];
    message=hint;
    update();
    field.focus();
  }
  create.onsubmit=e=>{
    e.preventDefault();if(locked())return;
    const known=providers,url=endpoint.value,modelId=model.value,auth=mode.value;
    let credential=auth==="anonymous"?null:keyInput.value;
    keyInput.value="";message="";
    const issue=providerInputIssue(url,modelId,auth,credential);
    if(issue)return reportIssue(issue,keyInput);
    return nativeOperation(async()=>{
      // Invoke once; clear the transient string reference before awaiting.
      const pending=bridge.createProviderProfile(known,url,modelId,auth,credential);
      credential=null;
      const receipt=await pending;
      const next=await verifyActivation(receipt);
      if(receipt.status==="activated"){endpoint.value="";model.value=""}
      return next;
    },{mutation:true,label:"创建模型配置"});
  };
  activate.onsubmit=e=>{
    e.preventDefault();const profile=selected();if(locked()||!profile)return;
    const known=providers;let credential=profile.mode==="anonymous"?null:activateKey.value;
    activateKey.value="";message="";
    const issue=providerCredentialIssue(profile.mode,credential);
    if(issue)return reportIssue(issue,activateKey);
    return nativeOperation(async()=>{
      const pending=bridge.activateProviderProfile(known,profile.id,profile.revision,credential);
      credential=null;
      return verifyActivation(await pending);
    },{mutation:true,label:"启用模型配置"});
  };
  return {update,refresh:refreshStatus};
}

/** Built-in request governance settings. This only changes the outbound
 * request copy at dispatch time; durable transcript rows and local notes stay
 * untouched. Native consent still reviews the exact resulting request. */
function createPurgeView(){
  const enabled=$("purge-enabled"),position=$("purge-position"),preset=$("purge-preset"),
    rules=$("purge-rules"),save=$("purge-save"),status=$("purge-status");
  const sample=$("purge-sample"),preview=$("purge-preview"),clear=$("purge-clear"),
    previewStatus=$("purge-preview-status"),result=$("purge-result"),output=$("purge-preview-output");
  let previewVersion=0,previewing=false;
  let loaded=null,message="",busy=false;
  const available=()=>!!bridge&&snapshot?.capabilities?.modelSetup===true;
  const locked=()=>!available()||!loaded||busy||bridgeBusy||bridgeUncertain;
  const rulesText=list=>(list??[]).map(rule=>rule.from+" => "+rule.to).join("\n");
  function parseRules(text){
    const out=[];
    for(const raw of text.split(/\r?\n/)){
      const line=raw.trim();if(!line)continue;
      const at=line.indexOf("=>");if(at<0)throw Error("改写规则格式应为：原文 => 改写");
      const from=line.slice(0,at).trim(),to=line.slice(at+2).trim();
      if(!from)throw Error("改写规则的原文不能为空");
      out.push({from,to,enabled:true});
    }
    return out;
  }
  function draftSettings(){
    const presetText=preset.value===loaded.preset?loaded.settings.presetText:preset.value;
    const rewriteRules=rules.value===loaded.rules?loaded.settings.rewriteRules:parseRules(rules.value);
    return {enabled:enabled.checked,presetText,presetPosition:position.value,rewriteRules};
  }
  function previewMessage(text){
    previewStatus.textContent=text;
    previewStatus.hidden=!text;
  }
  function invalidatePreview(){
    previewVersion++;
    result.value="";
    output.hidden=true;
    previewMessage("");
  }
  function clearSample(){
    sample.value="";
    invalidatePreview();
  }
  clear.onclick=()=>{clearSample();update();sample.focus()};
  for(const field of [enabled,position,preset,rules,sample]){
    field.oninput=()=>{invalidatePreview();update()};
  }
  preview.onclick=async()=>{
    if(locked()||previewing||view!=="settings"||!sample.value.trim())return;
    invalidatePreview();
    let draft;
    try{draft=draftSettings()}catch(error){previewMessage(error.message);return}
    const version=previewVersion;
    previewing=true;update();previewMessage("正在本机预览…");
    try{
      const response=await bridge.previewPurgeSettings(draft,sample.value);
      if(version!==previewVersion)return;
      result.value=response.text;
      output.hidden=false;
      previewMessage(!draft.enabled?"请求治理已关闭，消息保持原样。":
        "改写 "+response.rewrites+" 处 · "+(response.presetInjected?"已注入预设":"未注入预设")+
        (response.text.trim()?"":" · 结果为空，请检查规则。"));
    }catch{
      if(version===previewVersion)previewMessage("无法预览，请检查规则和文本长度。未保存设置。");
    }finally{previewing=false;update()}
  };
  function show(next){
    invalidatePreview();
    enabled.checked=next.enabled;position.value=next.presetPosition;
    preset.value=next.presetText;rules.value=rulesText(next.rewriteRules);
    // Textareas normalize line endings. The line editor also cannot represent
    // disabled rules or every literal delimiter. Keep the exact native fields
    // until the corresponding displayed value is actually edited.
    loaded={settings:next,preset:preset.value,rules:rules.value};
  }
  function update(){
    const disabled=locked();
    if(view!=="settings"||!available())clearSample();
    for(const field of [enabled,position,preset,rules,save,sample])field.disabled=disabled;
    preview.disabled=disabled||previewing||!sample.value.trim();
    clear.disabled=!sample.value;
    status.textContent=busy?"正在同步破甲配置…":message||(!bridge?"尚未连接原生服务。":!available()?"当前原生服务未提供模型配置，破甲控制台不可用。":loaded?"已读取破甲配置。启用后仅影响之后发起的模型请求。":"尚未读取破甲配置。");
  }
  async function refresh(){
    invalidatePreview();
    if(!available()){loaded=null;update();return}
    busy=true;message="";update();
    try{show(await bridge.getPurgeSettings())}
    catch{loaded=null;message="破甲配置读取失败，未改变已有设置。"}
    finally{busy=false;update()}
  }
  save.onclick=async()=>{
    if(locked())return;
    let draft;
    try{draft=draftSettings()}
    catch(error){message=error.message;update();return}
    invalidatePreview();
    busy=true;message="";update();
    try{
      const next=await bridge.setPurgeSettings(draft);
      show(next);message="破甲配置已保存；仅影响之后发起的模型请求，不改写已有对话记录。";
    }catch{message="破甲配置保存失败或结果未确认，请重新读取核对。"}
    finally{busy=false;update()}
  };
  return {update,refresh};
}

/** Authoritative native records; drafts stay in memory and are never migrated
 * into or read from the existing browser local-note store. */
function createTranscriptView(){
  const panel=$("native-chat"),input=$("transcript-input"),refresh=$("transcript-refresh"),more=$("transcript-more"),save=$("transcript-save"),reconcile=$("transcript-reconcile"),
    send=$("model-send"),cancelModel=$("model-cancel"),checkModelButton=$("model-check"),
    openModelSettings=$("model-open-settings"),openWorkspaces=$("model-open-workspaces");
  const states=new Map();let shownKey=null,loaded=null,rendered=null,focusIntent=null,modelTimer=null,renderedRecovery=null;
  // Actual owned runtime cannot exist without body storage. This fallback
  // permits durable reply readback when profile metadata is busy/unavailable,
  // but never grants a profile or send permission.
  const body=(s=snapshot)=>providers?.transcriptBody===true||(s?.capabilities?.modelSetup===true&&s.capabilities.runtime===true);
  const waiting=m=>!!m&&["requesting","admitted","unknown","verifying"].includes(m.state);
  const keyOf=scope=>scope?scope.id+":"+scope.workspaceEpoch:null;
  const currentScope=()=>transcriptScope(snapshot);
  const draft=key=>{if(!states.has(key))states.set(key,{text:"",pending:null,model:null,recoveryUnknown:false,recovery:null,recoveryPending:null,recoveryMessage:"",recoveryPage:0});return states.get(key)};
  const currentLoaded=()=>loaded&&loaded.key===shownKey&&loaded.revision===snapshot?.revision;
  const recoveryEnabled=s=>s?.capabilities?.modelRecovery===true&&!s.capabilities.runtime;
  const requiresRecovery=s=>recoveryEnabled(s)&&(providers===null||providers===undefined||body(s));
  const freshRecovery=(s,box)=>!!box?.recovery&&box.recovery.revision===s?.revision;
  const recoveryBlocked=(s,box)=>!!box?.recoveryPending||!!box?.recoveryUnknown||
    (requiresRecovery(s)&&(!freshRecovery(s,box)||box.recovery.candidates.length>0));
  function renderRecovery(s,scope,box){
    const area=$("model-recovery"),other=!!scope&&recoveryEnabled(s)&&s.runs.some(r=>r.phase!=="closed"&&(r.workspaceId!==scope.id||r.workspaceEpoch!==scope.workspaceEpoch));
    const candidates=requiresRecovery(s)&&freshRecovery(s,box)?box.recovery.candidates:[];
    const pending=box?.recoveryPending,unknown=requiresRecovery(s)&&(!freshRecovery(s,box)||box?.recoveryUnknown);
    const candidateIds=new Set(candidates.map(c=>c.runId));
    const localOther=!!scope&&recoveryEnabled(s)&&s.runs.some(r=>r.phase!=="closed"&&r.workspaceId===scope.id&&r.workspaceEpoch===scope.workspaceEpoch&&!candidateIds.has(r.id));
    const visible=recoveryEnabled(s)&&(requiresRecovery(s)||other||localOther||!!box?.recoveryMessage);
    area.hidden=!visible;
    const state=[visible,box?.recovery,box?.recoveryPage,pending,unknown,other,localOther,bridgeBusy,bridgeUncertain,s?.revision,box?.recoveryMessage];
    if(renderedRecovery?.every((v,i)=>v===state[i]))return other||localOther;
    renderedRecovery=state;area.replaceChildren();
    if(!visible)return false;
    if(other)area.append(el("p","其他工作区仍有未结束任务，请选择其所属工作区核对。"));
    if(localOther)area.append(el("p","当前工作区仍有其他未结束任务，请在原生任务中核对。"));
    if(box?.recoveryMessage)area.append(el("p",box.recoveryMessage));
    if(unknown)area.append(el("p","历史模型任务尚未核验，请读取原生记录。不会重发。"));
    if(pending)area.append(el("p","结束本地任务的结果尚待核验。仅可重新读取状态，不会自动重试。若持续无法核验，请关闭应用后重新打开再核对。"));
    if(candidates.length){
      area.append(el("p","上次运行留下 "+candidates.length+" 个未结算的模型任务。远端是否完成或产生费用均无法确认。"));
      const page=Math.min(box.recoveryPage,Math.floor((candidates.length-1)/20)),list=el("ul");
      for(const c of candidates.slice(page*20,page*20+20)){
        const row=el("li"),label=el("p","消息 #"+c.userMessageId+" · 任务 #"+c.runId);
        const action=el("button","确认结束本地任务（远端结果仍未知）");
        action.type="button";action.id="model-recover-"+c.runId;
        action.setAttribute("aria-label","确认结束本地任务 #"+c.runId+"（消息 #"+c.userMessageId+"，远端结果仍未知）");
        action.disabled=bridgeBusy||bridgeUncertain||!!pending||unknown;
        action.onclick=()=>closeRecovery(c);row.append(label,action);list.append(row);
      }
      area.append(list);
      for(const [label,delta] of [["上一页",-1],["下一页",1]]){
        if(candidates.length<=20)break;
        const button=el("button",label);button.type="button";button.disabled=delta<0?page===0:(page+1)*20>=candidates.length;
        button.onclick=()=>{box.recoveryPage=page+delta;update()};area.append(button);
      }
    }
    return other||localOther;
  }
  function acceptPage(s,scope,prior,page){
    const key=keyOf(scope),entries=[...prior,...page.entries];
    const box=draft(key);
    // A receipt that contradicts the stored row is not admitted to the view.
    if(box.pending?.receipt){
      const found=entries.find(e=>e.id===box.pending.receipt.messageId);
      if(found&&(found.revision!==box.pending.receipt.revision||found.role!=="user"||found.replyTo!==null||found.text!==box.pending.text))throw Error("stored message receipt mismatch");
      if(found){box.pending=null;box.text=""}
    }
    loaded={key,revision:s.revision,entries,next:page.nextAfterRevision};
  }
  function update(){
    const scope=currentScope(),key=keyOf(scope);
    if(shownKey!==key){shownKey=key;if(loaded?.key!==key)loaded=null;rendered=undefined;}
    const box=key?draft(key):null,active=view==="native-chat";
    if(!active)focusIntent=null;
    if(active&&bridgeBusy&&panel.contains(document.activeElement))focusIntent=document.activeElement.id;
    panel.setAttribute("data-empty", String(!loaded?.entries.length));
    $("transcript-scope").textContent=scope?scope.title+" · #"+scope.id:"原生工作区记录";
    panel.setAttribute("aria-busy",String(bridgeBusy));
    const fresh=currentLoaded(),tail=fresh&&loaded.next===null;
    let status;
    if(!bridge)status="未连接原生服务。本地记录仍可独立使用。";
    else if(bridgeBusy)status="等待原生服务…";
    else if(!snapshot)status="原生状态未确认，请读取原生记录。";
    else if(snapshot.capabilities.transcript!==true)status="当前服务未开放原生记录能力。";
    else if(!scope)status="尚未选择原生工作区，请到团队任务中创建或选择。";
    else if(box.pending)status=box.pending.receipt?"原生提交回执已取得，记录尚待核验。仅可读取，不会重发。":"保存结果未确认。请读取原生记录并人工核对，不会重发。";
    else if(!fresh)status="原生记录尚未读取或版本已变更，请读取当前记录。";
    else if(!tail)status="仍有后续记录，请加载到末尾后保存。";
    else status=loaded.entries.length?
      (snapshot.capabilities.modelSetup===true&&body()?"原生记录已核验。发送模型需原生确认。":"原生记录已核验。不会调用模型。"):
      "此工作区尚无原生记录。";
    $("transcript-status").textContent=status;
    const modelState=box?.model,profile=activeModelProfile(providers);
    const canEdit=!!scope&&!!tail&&!bridgeBusy&&!bridgeUncertain&&!box.pending&&!recoveryBlocked(snapshot,box)&&!waiting(modelState)&&
      !(snapshot?.capabilities?.modelSetup===true&&snapshot.capabilities.runtime===true&&providers===null);
    input.disabled=!canEdit;
    if(input.value!==(box?.text??""))input.value=box?.text??"";
    $("transcript-count").textContent=transcriptTextBytes(input.value)+" / "+(body()?65536:2000)+" UTF-8 字节 · Ctrl / ⌘ + Enter "+(profile&&snapshot?.capabilities.runtime?"发送":"保存");
    try{transcriptText(input.value,body());save.disabled=!canEdit}catch{save.disabled=true}
    send.hidden=!profile||!snapshot?.capabilities.runtime;
    send.disabled=save.disabled||send.hidden;
    const text=modelState?({requesting:"等待原生发送确认…",admitted:!snapshot?.capabilities.runtime?"发现未结算的模型任务；当前模型服务未启用，远端结果不确定。仅可核对，不会重发。":modelState.cancelRequested?"已请求取消，正在核对。远端结果尚不确定。":"已提交模型，等待真实回复…",unknown:"模型操作结果尚未确认。请核对状态，不要重复发送。",verifying:"模型已结束，正在核验原生回复…",completed:"已核验原生模型回复。",denied:"消息已保存；未批准发送。","not-attempted":"消息已保存；模型请求未尝试。","remote-outcome-unknown":"本地模型任务已结束；远端结果不确定。未生成虚构回复。"}[modelState.state]??""):
      box?.recoveryUnknown?"历史模型状态尚未核验，请重新读取原生记录。不会重发。":profile?"当前模型："+profile.model+" · 发送前需要原生确认。":"未启用模型，仅保存记录。";
    $("model-status").textContent=text;
    const fragment=active&&modelState?.state==="admitted"&&!modelState.cancelRequested&&
      modelState.status?.revision===snapshot?.revision ? modelState.status?.preview : "";
    const live=$("live-text");
    $("live-reply").hidden=!fragment;
    if(live.textContent!==(fragment||"")){
      const follow=live.scrollHeight-live.scrollTop-live.clientHeight<32;
      live.textContent=fragment||"";
      if(follow)live.scrollTop=live.scrollHeight;
    }
    const recoveryNavigation=renderRecovery(snapshot,scope,box);
    openModelSettings.hidden=snapshot?.capabilities?.modelSetup!==true||!!profile;
    openWorkspaces.hidden=snapshot?.capabilities?.modelSetup!==true||!!scope&&!recoveryNavigation;
    openWorkspaces.textContent=scope?"查看未结束任务 / 选择工作区":"选择工作区";
    checkModelButton.hidden=!waiting(modelState)||modelState?.state==="requesting";
    checkModelButton.disabled=bridgeBusy||!scope;
    cancelModel.hidden=!(snapshot?.capabilities.runtime===true&&modelState?.status?.phase==="dispatch-uncertain"&&!modelState.status.cancelRequested&&!modelState.cancelRequested&&!modelState.cancelUnknown&&modelState.status.revision===snapshot?.revision);
    cancelModel.disabled=bridgeBusy||bridgeUncertain||cancelModel.hidden;
    refresh.disabled=!bridge||bridgeBusy;
    more.hidden=!fresh||loaded.next===null;
    more.disabled=bridgeBusy||loaded?.entries.length>=10000;
    reconcile.hidden=!(box?.pending&&tail&&!bridgeBusy);
    // A deliberate reset discards the unknown draft, never resends it.
    if(rendered!==loaded){
      const entries=$("transcript-entries");
      const atEnd = entries.scrollHeight - entries.scrollTop - entries.clientHeight < 32;
      const follow = active && atEnd && rendered?.next === null && loaded?.entries.length > rendered.entries.length;
      entries.replaceChildren();
      for(const e of loaded?.entries??[]){
        const item=el("article",e.text,"message"+(e.role==="assistant"?" assistant-entry":""));
        appendMessageMeta(item,e.role==="user"?(body()?"我的原生记录":"我的原生记录 · 未调用模型"):"原生已确认回复",e.text,text=>{
          if(view!=="native-chat"||input.disabled||!currentLoaded()||shownKey!==key)return;
          insertQuote(input,text,body());
        });
        entries.append(item);
      }
      if (follow) entries.scrollTop = entries.scrollHeight;
      rendered=loaded;
    }
    if(active&&!bridgeBusy&&focusIntent){
      const last=$(focusIntent);if(document.activeElement===document.body||panel.contains(document.activeElement)){(last&&!last.disabled&&!last.hidden?last:refresh).focus()}focusIntent=null;
    }
    scheduleModelCheck();
  }
  function scheduleModelCheck(){
    if(modelTimer!==null){clearTimeout(modelTimer);modelTimer=null}
    const scope=currentScope(),m=scope?draft(keyOf(scope)).model:null;
    if(view!=="native-chat"||bridgeBusy||!waiting(m)||m.state==="requesting"||m.polls>=1200)return;
    modelTimer=setTimeout(()=>{modelTimer=null;void checkModel(true)},m.state==="admitted"&&m.polls<600?250:1000);
  }
  function matchModel(m,status){
    if(status.userMessageId!==m.userMessageId||status.profileId!==m.profileId||status.profileRevision!==m.profileRevision||(m.runId&&m.runId!==status.runId))throw Error("model binding mismatch");
  }
  async function readModel(fresh,scope,m){
    const status=await bridge.readModelRunStatus(fresh,m.userMessageId);
    if(status===null){m.status=null;m.state="unknown";return}
    matchModel(m,status);m.status=status;m.runId=status.runId;
    if(status.phase==="dispatch-uncertain"){m.state="admitted";return}
    m.state="verifying";
    const known=loaded?.key===keyOf(scope)?loaded.entries:[];
    const find=entries=>entries.find(e=>e.id===status.resultMessageId);
    let result=find(known);
    // Advance the authoritative scoped transcript even on a failed/cancelled
    // model outcome; this unlocks ordinary editing at the actual current revision.
    if(loaded?.revision!==fresh.revision||loaded?.key!==keyOf(scope)||(!status.termination&&!result)){
      const after=known.at(-1)?.revision??0;
      if(known.length>=10000)throw Error("model transcript history bound");
      const page=await bridge.readTranscript(fresh,after,Math.min(100,10000-known.length),known,body(fresh));
      acceptPage(fresh,scope,known,page);
      result=find(loaded.entries);
    }
    if(status.termination!==null){m.state=status.termination;await readProviders(fresh);return}
    if(!result&&loaded.next===null)throw Error("model reply missing");
    if(result){
      if(result.role!=="assistant"||result.replyTo!==m.userMessageId||result.revision>fresh.revision)throw Error("model reply mismatch");
      m.state="completed";await readProviders(fresh);
    }
  }
  async function restoreModelFromTail(fresh,scope,box){
    if(recoveryEnabled(fresh)||box.model||!fresh.capabilities.modelSetup||!body(fresh)||loaded?.next!==null)return;
    box.recoveryUnknown=false;
    const last=loaded.entries.filter(e=>e.role==="user").at(-1);
    if(!last)return;
    try{
      const status=await bridge.readModelRunStatus(fresh,last.id);
      if(status){
        box.model={userMessageId:last.id,profileId:status.profileId,profileRevision:status.profileRevision,runId:status.runId,state:"admitted",status,polls:0,cancelRequested:false,cancelUnknown:false};
        await readModel(fresh,scope,box.model);
      }
    }catch{if(box.model){box.model.status=null;box.model.state="unknown"}else box.recoveryUnknown=true}
  }
  async function readRecovery(fresh,scope,box){
    if(!requiresRecovery(fresh))return;
    box.recoveryUnknown=false;
    try{
      if(!body(fresh))throw Error("body storage unknown");
      const actual=await bridge.priorModelRecoveryCandidates(fresh);
      if(box.recoveryPending){
        const c=box.recoveryPending;
        const status=await bridge.readModelRunStatus(fresh,c.userMessageId);
        if(!status||status.runId!==c.runId||status.profileId!==c.profileId||status.profileRevision!==c.profileRevision||status.cancelRequested!==c.cancelRequested||status.phase!=="closed"||status.termination!=="remote-outcome-unknown"||status.resultMessageId!==null||actual.candidates.some(r=>r.runId===c.runId||r.userMessageId===c.userMessageId))throw Error("prior closure unconfirmed");
        box.recoveryPending=null;
        box.recoveryMessage="已结束本地任务；远端结果仍未知。未重新发送。";
        if(box.model?.runId===c.runId)box.model=null;
      }
      box.recovery=actual;
    }catch{box.recovery=null;box.recoveryUnknown=true}
  }
  function closeRecovery(candidate){
    const s=snapshot,scope=currentScope(),box=scope?draft(keyOf(scope)):null;
    if(!scope||!requiresRecovery(s)||!freshRecovery(s,box)||box.recoveryUnknown||box.recoveryPending||bridgeBusy||bridgeUncertain||!box.recovery.candidates.some(c=>c===candidate))return;
    const known=box.recovery;
    return nativeOperation(async()=>{
      box.recoveryPending=candidate;box.recoveryMessage="";
      let receipt;
      try{receipt=await bridge.closePriorModelRun(s,known,candidate.runId,candidate.userMessageId)}
      catch{/* acknowledgement is unknown; reconcile by read only */}
      const fresh=await bridge.snapshot(),nextScope=transcriptScope(fresh);
      if(keyOf(nextScope)!==keyOf(scope)||fresh.capabilities.runtime||fresh.revision<(receipt?.revision??s.revision))throw Error("prior closure scope unconfirmed");
      if(receipt?.status==="denied"){box.recoveryPending=null;box.recoveryMessage="未确认结束，任务仍待核对。"}
      await readRecovery(fresh,nextScope,box);
      if(box.recoveryPending||box.recoveryUnknown)throw Error("prior closure unconfirmed");
      // Re-read the transcript at its new revision, never manufacture a row.
      // Closure proof remains true even if this independent read is unavailable.
      try{const page=await bridge.readTranscript(fresh,0,100,[],body(fresh));acceptPage(fresh,nextScope,[],page)}catch{loaded=null}
      return fresh;
    },{mutation:true,label:"结束本地模型任务"});
  }
  function checkModel(automatic=false){
    const s=snapshot,scope=currentScope(),box=scope?draft(keyOf(scope)):null,m=box?.model;
    if(!s||!scope||!waiting(m)||m.state==="requesting"||bridgeBusy)return;
    if(!automatic)m.polls=0;
    m.polls++;
    return nativeOperation(async()=>{
      const fresh=await bridge.snapshot(),nextScope=transcriptScope(fresh);
      if(keyOf(nextScope)!==keyOf(scope))throw Error("model scope changed");
      try{await readModel(fresh,nextScope,m)}
      catch{m.status=null;m.state="unknown"}
      return fresh;
    });
  }
  refresh.onclick=()=>nativeOperation(async()=>{
    const fresh=await bridge.snapshot(),scope=transcriptScope(fresh),box=scope?draft(keyOf(scope)):null;
    // Provider metadata is unavailable during unresolved model admission.
    // Do not erase a confirmed active selection or block transcript/status reads.
    if(!waiting(box?.model)||recoveryEnabled(fresh))await readProviders(fresh);
    if(scope){
      await readRecovery(fresh,scope,box);
      const page=await bridge.readTranscript(fresh,0,100,[],body(fresh));acceptPage(fresh,scope,[],page);
      if(!recoveryEnabled(fresh)&&box.model&&waiting(box.model)){try{await readModel(fresh,scope,box.model)}catch{box.model.status=null;box.model.state="unknown"}}
      else await restoreModelFromTail(fresh,scope,box);
    }
    return fresh;
  });
  more.onclick=()=>{const s=snapshot,scope=currentScope(),known=loaded;if(!scope||!currentLoaded()||known.next===null||bridgeBusy||known.entries.length>=10000)return;
    return nativeOperation(async()=>{const page=await bridge.readTranscript(s,known.next,Math.min(100,10000-known.entries.length),known.entries,body(s));acceptPage(s,scope,known.entries,page);await restoreModelFromTail(s,scope,draft(keyOf(scope)));return s});
  };
  input.oninput=()=>{if(shownKey&&!input.disabled){draft(shownKey).text=input.value;update()}};
  function submit(toModel){
    const s=snapshot,scope=currentScope(),known=loaded,selected=providers,profile=activeModelProfile(selected);
    if(!scope||!currentLoaded()||known.next!==null||bridgeBusy||bridgeUncertain||save.disabled||(toModel&&(!profile||send.disabled)))return;
    const box=draft(keyOf(scope));if(box.pending||waiting(box.model))return;
    let text;try{text=transcriptText(box.text,body())}catch{return}
    return nativeOperation(async()=>{
      box.pending={text,receipt:null};
      const receipt=await bridge.appendUserMessage(s,text,body());box.pending.receipt=receipt;
      const fresh=await bridge.snapshot(),nextScope=transcriptScope(fresh);
      if(keyOf(nextScope)!==keyOf(scope)||fresh.revision<receipt.revision)throw Error("transcript scope or revision changed");
      const prior=known.entries,after=prior.at(-1)?.revision??0;
      const page=await bridge.readTranscript(fresh,after,100,prior,body());
      acceptPage(fresh,scope,prior,page);
      if(!toModel)return fresh;
      // Never send until this exact new user row has been read back.
      if(box.pending||loaded.next!==null||!loaded.entries.some(e=>e.id===receipt.messageId&&e.revision===receipt.revision&&e.role==="user"&&e.replyTo===null&&e.text===text))throw Error("user record unconfirmed");
      const m={userMessageId:receipt.messageId,profileId:profile.id,profileRevision:profile.revision,runId:null,state:"requesting",status:null,polls:0,cancelRequested:false,cancelUnknown:false};
      box.model=m;
      try{
        const result=await bridge.sendModelMessage(fresh,receipt.messageId,selected);
        if(result.status==="admitted"){m.runId=result.runId;m.state="admitted"}
        else m.state=result.status;
        const actual=await bridge.snapshot();
        if(keyOf(transcriptScope(actual))!==keyOf(scope)||(result.status==="admitted"&&actual.revision<result.revision))throw Error("model admission unconfirmed");
        return actual;
      }catch{m.status=null;m.state="unknown";throw Error("model outcome unconfirmed")}
    },{mutation:true,label:toModel?"发送模型消息":"保存原生记录"});
  }
  $("transcript-form").onsubmit=e=>{e.preventDefault();return submit(false)};
  send.onclick=()=>submit(true);
  openModelSettings.onclick=()=>show("settings");
  openWorkspaces.onclick=()=>show("team");
  checkModelButton.onclick=()=>checkModel(false);
  cancelModel.onclick=()=>{
    const s=snapshot,scope=currentScope(),m=scope?draft(keyOf(scope)).model:null;
    if(!s||!m?.status||cancelModel.disabled||bridgeBusy||bridgeUncertain)return;
    const status=m.status;
    return nativeOperation(async()=>{
      try{
        const receipt=await bridge.cancelModelRun(s,status);
        m.cancelRequested=true;m.status=null;
        const fresh=await bridge.snapshot();
        if(keyOf(transcriptScope(fresh))!==keyOf(scope)||fresh.revision<receipt.revision)throw Error("cancel receipt unconfirmed");
        return fresh;
      }catch{m.cancelUnknown=true;m.status=null;m.state="unknown";throw Error("cancel outcome unconfirmed")}
    },{mutation:true,label:"请求停止模型"});
  };
  input.onkeydown=e=>{if(!e.isComposing&&e.key==="Enter"&&(e.ctrlKey||e.metaKey)){e.preventDefault();if(!send.hidden&&!send.disabled)send.click();else $("transcript-form").requestSubmit()}};
  reconcile.onclick=()=>{const scope=currentScope();if(!scope||!currentLoaded()||loaded.next!==null||bridgeBusy)return;const box=draft(keyOf(scope));if(!box.pending)return;box.pending=null;box.text="";update();notify("已人工清除待确认草稿，未重发。")};
  return {update,refresh:()=>refresh.onclick(),hasActiveModel:()=>recoveryEnabled(snapshot)?[...states.values()].some(box=>!!box.recoveryPending)||!!(currentScope()&&recoveryBlocked(snapshot,draft(keyOf(currentScope())))): [...states.values()].some(box=>waiting(box.model)||box.recoveryUnknown)};
}

/** Separate durable catalog UI. Never creates browser-local task records or
 * replays a possibly admitted edit. All permissions come from the native host. */
function createTeamCatalogView(){
  const panel=$("team-catalog"),board=$("catalog-board"),editor=$("catalog-editor"),refresh=$("catalog-refresh"),reconcile=$("catalog-reconcile");
  const drafts=new Map();
  let loaded=null,rendered=null,renderedDraft=null,renderedLocked=null,shownKey=null,focusId=null;
  const keyOf=s=>s?s.workspaceId+":"+s.workspaceEpoch:null;
  const scope=()=>teamCatalogScope(snapshot);
  const fresh=()=>loaded&&keyOf(loaded)===shownKey&&loaded.revision===snapshot?.revision;
  const draft=()=>drafts.get(shownKey);
  const locked=()=>bridgeBusy||bridgeUncertain||!fresh()||!!draft()?.pending||!!(draft()&&draft().revision!==loaded?.revision);
  const names={"human":"人工成员","agent-seat":"计划智能体席位","human-manual":"人工任务","planned-execution":"计划执行任务","unassigned":"待分配","dependency-blocked":"等待依赖","ready-manual":"人工任务就绪","execution-prerequisites-met":"执行条件已满足（未启动）","manual-completed":"人工已完成"};
  function button(label,id,handler){const b=el("button",label);b.type="button";b.id=id;b.onclick=handler;return b}
  function begin(type,item=null){
    if(locked()||draft())return;
    let value={type};
    if(type==="create-member")Object.assign(value,{kind:"human",name:"",roleLabel:""});
    if(type==="create-task")Object.assign(value,{kind:"human-manual",title:"",description:"",dependencies:[]});
    if(type==="edit-member")Object.assign(value,{memberId:item.id,name:item.name,roleLabel:item.roleLabel});
    if(type==="edit-task")Object.assign(value,{taskId:item.id,title:item.title,description:item.description});
    if(type==="assign")Object.assign(value,{taskId:item.id,memberId:item.assignee});
    if(type==="set-dependencies")Object.assign(value,{taskId:item.id,dependencies:[...item.dependencies]});
    drafts.set(shownKey,{value,revision:loaded.revision,pending:false});update();
    editor.querySelector("input,select,textarea")?.focus();
  }
  function renderBoard(){
    board.replaceChildren();
    if(!fresh())return;
    const controls=el("div",undefined,"catalog-actions"),canEdit=!locked()&&!draft();
    const memberCreate=button("添加原生成员","catalog-create-member",()=>begin("create-member")),taskCreate=button("创建原生任务","catalog-create-task",()=>begin("create-task"));
    memberCreate.disabled=!canEdit||loaded.members.length>=128;taskCreate.disabled=!canEdit||loaded.tasks.length>=1024;
    controls.append(memberCreate,taskCreate);board.append(controls);
    const memberHeading=el("h3","成员（"+loaded.members.length+"）"),memberList=el("ul",undefined,"catalog-list");board.append(memberHeading,memberList);
    if(!loaded.members.length)memberList.append(el("li","暂无原生成员。","section-hint"));
    for(const m of loaded.members){
      const row=el("li",undefined,"catalog-row"),content=el("div");
      content.append(el("strong",m.name+" · #"+m.id),el("p",names[m.kind]+" · "+m.roleLabel));
      const edit=button("编辑成员","catalog-member-edit-"+m.id,()=>begin("edit-member",m));edit.setAttribute("aria-label","编辑成员 "+m.name+" · #"+m.id);edit.disabled=!canEdit;row.append(content,edit);memberList.append(row);
    }
    const taskHeading=el("h3","任务（"+loaded.tasks.length+"）"),taskList=el("ul",undefined,"catalog-list");board.append(taskHeading,taskList);
    if(!loaded.tasks.length)taskList.append(el("li","暂无原生任务。","section-hint"));
    const {members,tasks}=teamCatalogIndex(loaded);
    const memberName=id=>members.get(id)?.name??"未分配",taskName=id=>tasks.get(id)?.title??"#"+id;
    for(const t of loaded.tasks){
      const row=el("li",undefined,"catalog-row catalog-task"),content=el("div");
      content.append(el("strong",t.title+" · #"+t.id),el("p",names[t.kind]+" · "+names[t.status]),el("p","负责人："+memberName(t.assignee)+(t.assignee?" · #"+t.assignee:"") ));
      if(t.description)content.append(el("p",t.description,"catalog-description"));
      if(t.dependencies.length)content.append(el("p","依赖："+t.dependencies.map(id=>taskName(id)+" · #"+id).join("、")));
      if(t.blockedBy.length)content.append(el("p","等待："+t.blockedBy.map(id=>taskName(id)+" · #"+id).join("、")));
      const actions=el("div",undefined,"catalog-actions");
      for(const [type,label] of [["edit-task","编辑任务"],["assign","分配成员"],["set-dependencies","调整依赖"]]){
        const b=button(label,"catalog-"+type+"-"+t.id,()=>begin(type,t));b.setAttribute("aria-label",label+" "+t.title+" · #"+t.id);b.disabled=!canEdit||t.manualCompletedRevision!==null;actions.append(b);
      }
      row.append(content,actions);taskList.append(row);
    }
  }
  function renderEditor(){
    editor.replaceChildren();const d=draft();if(!d)return;
    const v=d.value,form=el("form",undefined,"catalog-form"),fields=el("fieldset");
    const action=v.type,heading={"create-member":"添加原生成员","edit-member":"编辑成员","create-task":"创建原生任务","edit-task":"编辑任务","assign":"分配成员","set-dependencies":"调整依赖"}[action];
    fields.append(el("legend",heading));fields.disabled=locked();
    function field(label,key,tag="input",opts={}){
      const name=el("label",label),node=el(tag);node.id="catalog-field-"+key;name.htmlFor=node.id;
      if(opts.options)for(const [val,text] of opts.options){const o=el("option",text);o.value=val;node.append(o)}
      if(opts.max)node.maxLength=opts.max;if(tag==="textarea")node.rows=3;
      node.value=v[key]??"";node.oninput=()=>{v[key]=node.value;valid()};fields.append(name,node);return node;
    }
    function dependencyField(){
      const group=el("fieldset",undefined,"catalog-dependencies");group.append(el("legend","前置任务（最多 64 项）"));
      for(const t of loaded?.tasks??[]){if(t.id===v.taskId)continue;const label=el("label"),c=el("input");c.type="checkbox";c.checked=v.dependencies.includes(t.id);c.onchange=()=>{v.dependencies=c.checked?[...v.dependencies,t.id]:v.dependencies.filter(x=>x!==t.id);valid()};label.append(c,el("span",t.title+" · #"+t.id));group.append(label)}
      if(group.children.length===1)group.append(el("p","暂无可选前置任务。","section-hint"));fields.append(group);
    }
    if(action==="create-member")field("成员类型","kind","select",{options:[["human","人工成员"],["agent-seat","计划智能体席位（未配置运行时）"]]});
    if(action==="create-member"||action==="edit-member"){field("成员名称","name","input",{max:80});field("角色说明","roleLabel","input",{max:80})}
    if(action==="create-task")field("任务类型","kind","select",{options:[["human-manual","人工任务"],["planned-execution","计划执行任务（未启动）"]]});
    if(action==="create-task"||action==="edit-task"){field("任务标题","title","input",{max:160});field("任务描述（最多 1000 UTF-8 字节）","description","textarea")}
    if(action==="create-task"||action==="set-dependencies")dependencyField();
    if(action==="assign"){
      const t=loaded?.tasks.find(t=>t.id===v.taskId),kind=t?.kind==="human-manual"?"human":"agent-seat";
      const input=field("负责人","memberId","select",{options:[["","不分配负责人"],...(loaded?.members??[]).filter(m=>m.kind===kind).map(m=>[m.id,m.name+" · #"+m.id])]});
      input.oninput=()=>{v.memberId=input.value||null;valid()};
    }
    const message=el("p",undefined,"section-hint"),save=el("button","保存原生目录","primary");save.type="submit";save.id="catalog-save";
    function valid(){try{if(locked())throw Error();teamEditPayload(v,loaded);save.disabled=false;message.textContent="仅保存目录，不执行或审核任务。"}catch{save.disabled=true;message.textContent=locked()?"目录已变更或结果待确认，请核对后再编辑。":"请检查必填字段、字节限制和依赖关系。"}}
    const cancel=button("取消编辑","catalog-cancel",()=>{if(d.pending||bridgeBusy)return;drafts.delete(shownKey);update();refresh.focus()});
    cancel.disabled=bridgeBusy||d.pending;
    fields.append(message,save);form.append(fields,cancel);editor.append(form);valid();
    form.onsubmit=e=>{
      e.preventDefault();if(save.disabled||locked()||d!==draft())return;
      const s=snapshot,old=loaded,key=shownKey;let operation;try{operation=teamEditPayload(v,old)}catch{return}
      return nativeOperation(async()=>{
        d.pending=true;
        const receipt=await bridge.editTeamCatalog(s,old,operation);
        const next=await bridge.snapshot(),nextScope=teamCatalogScope(next);
        if(keyOf(nextScope)!==key||next.revision!==receipt.snapshot.revision)throw Error("team scope changed");
        const actual=await bridge.readTeamCatalog(next);
        if(JSON.stringify(actual)!==JSON.stringify(receipt.snapshot))throw Error("team receipt mismatch");
        loaded=actual;drafts.delete(key);return next;
      },{mutation:true,label:"保存团队目录"});
    };
  }
  function update(){
    const s=scope(),key=keyOf(s),active=view==="team",wasFocused=panel.contains(document.activeElement);
    if(wasFocused&&document.activeElement.id)focusId=document.activeElement.id;
    if(shownKey!==key){shownKey=key;loaded=null;rendered=null;renderedDraft=null;renderedLocked=null}
    panel.hidden=!s;
    if(!s){board.replaceChildren();editor.replaceChildren();focusId=null;return}
    panel.setAttribute("aria-busy",String(bridgeBusy));
    const d=draft(),isFresh=fresh(),isLocked=locked();
    $("catalog-status").textContent=bridgeBusy?"等待原生服务…":d?.pending?"保存结果尚未确认。请读取目录并人工核对，不会自动重发。":!isFresh?"请读取当前原生工作区的团队目录。":d&&d.revision!==loaded.revision?"目录版本已变更，请取消旧编辑后重新选择。":"原生目录已核验 · 版本 "+loaded.revision;
    refresh.disabled=bridgeBusy;
    reconcile.hidden=!(d?.pending&&isFresh&&!bridgeBusy);
    if(rendered!==loaded||renderedDraft!==d||renderedLocked!==isLocked){
      renderBoard();renderEditor();rendered=loaded;renderedDraft=d;renderedLocked=isLocked;
    }
    if(active&&!bridgeBusy&&focusId&&(!document.activeElement||document.activeElement===document.body||panel.contains(document.activeElement))){const target=$(focusId);(target&&!target.matches(":disabled")&&!target.hidden?target:refresh).focus();focusId=null}
    else if(!active)focusId=null;
  }
  refresh.onclick=()=>nativeOperation(async()=>{
    const next=await bridge.snapshot(),nextScope=teamCatalogScope(next);
    if(nextScope){const actual=await bridge.readTeamCatalog(next);loaded=actual;shownKey=keyOf(nextScope)}
    else loaded=null;
    return next;
  });
  reconcile.onclick=()=>{if(!draft()?.pending||!fresh()||bridgeBusy)return;drafts.delete(shownKey);update();refresh.focus();notify("已人工关闭待确认编辑，未重发。");};
  return {update};
}

$("open-nav").onclick = () => setNav(true);
$("close-nav").onclick = () => setNav(false);
$("scrim").onclick = () => closeNav();
$("back-to-notes").onclick = () => show("chat");
document.addEventListener("keydown", trapNav);

if (/Mac|iPhone|iPad/.test(navigator.platform)) {
  $("new-key").textContent = "⌘ ⇧ O";
  $("search-key").textContent = "⌘ K";
}
document.addEventListener("keydown", (event) => {
  if (event.defaultPrevented || event.isComposing || event.altKey || !(event.ctrlKey || event.metaKey)) return;
  if (event.key.toLowerCase() === "k" && !event.shiftKey) {
    event.preventDefault();
    setNav(true, false);
    $("history-search").focus();
    $("history-search").select();
  } else if (event.key.toLowerCase() === "o" && event.shiftKey) {
    event.preventDefault();
    if (!event.repeat) $("new-chat").click();
  }
});

const insertMenu = $("insert-menu");
const insertToggle = $("insert-toggle");
function toggleInsert(open) {
  insertMenu.hidden = !open;
  insertToggle.setAttribute("aria-expanded", String(open));
}
insertToggle.onclick = () => toggleInsert(insertMenu.hidden);
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !insertMenu.hidden) {
    toggleInsert(false);
    insertToggle.focus();
  }
});
function dismissInsert(event) {
  if (!insertMenu.hidden && !insertToggle.parentElement.contains(event.target)) toggleInsert(false);
}
document.addEventListener("pointerdown", dismissInsert);
document.addEventListener("focusin", dismissInsert);

// Preview is local to the explicit file chooser. Markdown is intentionally
// limited to blocks: HTML, links and embeds remain inert source text.
function previewMarkdown(lines) {
  const page = el("div", undefined, "preview-markdown");
  let list, fence, code = [];
  for (const line of lines) {
    const marker = /^ {0,3}(\x60{3,}|~{3,})/.exec(line)?.[1];
    if (fence) {
      if (marker?.startsWith(fence) && line.trim() === marker) {
        page.append(el("pre", code.join("\n")));
        fence = null;
        code = [];
      } else code.push(line);
      continue;
    }
    if (marker) {
      list = null;
      fence = marker;
      continue;
    }
    const bullet = /^\s*[-*+] (.*)$/.exec(line);
    if (bullet) {
      if (!list) page.append(list = el("ul"));
      list.append(el("li", bullet[1]));
      continue;
    }
    list = null;
    const heading = /^(#{1,6}) +(.+)$/.exec(line);
    if (heading) page.append(el("h" + heading[1].length, heading[2]));
    else if (line.startsWith("> ")) page.append(el("blockquote", line.slice(2)));
    else if (line.trim()) page.append(el("p", line));
  }
  if (fence) page.append(el("pre", code.join("\n")));
  return page;
}

function previewDiff(lines) {
  const diff = el("pre", undefined, "preview-diff");
  for (const line of lines) {
    const header = /^(diff |@@|--- |\+\+\+ )/.test(line);
    const kind = header ? "heading" : line.startsWith("+") ? "add" : line.startsWith("-") ? "remove" : "";
    diff.append(el("span", line + "\n", kind));
  }
  return diff;
}

// Never pass file.type or markup to a resource URL. Only known media
// signatures are given a locally chosen MIME type, never SVG or playlists.
function previewMediaType(bytes, name) {
  const magic = String.fromCharCode(...bytes.subarray(0, 12));
  if (magic.startsWith("\x89PNG\r\n\x1a\n")) return "image/png";
  if (magic.startsWith("\xff\xd8\xff")) return "image/jpeg";
  if (/^GIF8[79]a/.test(magic)) return "image/gif";
  if (magic.startsWith("RIFF") && magic.endsWith("WEBP")) return "image/webp";
  if (magic.startsWith("RIFF") && magic.endsWith("WAVE")) return "audio/wav";
  if (magic.startsWith("OggS")) return "audio/ogg";
  if (magic.startsWith("fLaC")) return "audio/flac";
  if (/\.mp3$/i.test(name) && (magic.startsWith("ID3") || (bytes[0] === 255 && (bytes[1] & 224) === 224))) return "audio/mpeg";
  if (/\.mp4$/i.test(name) && magic.slice(4, 8) === "ftyp") return "video/mp4";
  if (/\.webm$/i.test(name) && magic.startsWith("\x1aE\xdf\xa3")) return "video/webm";
}

function setupFilePreview() {
  const picker = $("preview-picker"), dialog = $("file-preview"), body = $("preview-body");
  const info = $("preview-info"), source = $("preview-source");
  const textLimit = 1024 * 1024;
  let selected, reader;

  function showMedia(file, mime) {
    if (file.size > 12 * textLimit) {
      info.textContent = "媒体预览仅支持 12 MiB 以内的文件。";
      return;
    }
    const tag = mime.startsWith("image/") ? "img" : mime.split("/")[0];
    const media = el(tag);
    if (tag === "img") media.alt = file.name;
    else {
      media.controls = true;
      media.disableRemotePlayback = true;
      media.preload = "metadata";
    }
    const fail = () => {
      if (selected !== file) return;
      body.replaceChildren();
      info.textContent = "文件损坏或当前窗口不支持此媒体格式。";
    };
    reader = new FileReader();
    reader.onerror = media.onerror = fail;
    reader.onload = () => {
      if (selected !== file) return;
      info.textContent = mime + " · " + file.size.toLocaleString() + " 字节";
      body.replaceChildren(media);
      media.src = reader.result;
    };
    reader.readAsDataURL(file.slice(0, file.size, mime));
  }

  function showText(file, bytes) {
    const partial = file.size > bytes.length;
    let text;
    try {
      text = new TextDecoder("utf-8", {fatal:true}).decode(bytes, {stream:partial});
    } catch { /* Non-UTF-8 files fall back to bytes. */ }
    if (text === undefined || text.includes("\0")) {
      const prefix = bytes.subarray(0, 256);
      info.textContent = "二进制或非 UTF-8 · 前 " + prefix.length + " 字节";
      const hex = Array.from(prefix, b => b.toString(16).padStart(2, "0")).join(" ");
      body.append(el("pre", hex));
      return;
    }
    const format = /\.(md|markdown)$/i.test(file.name) ? "Markdown"
      : /\.(diff|patch)$/i.test(file.name) ? "Diff" : "UTF-8";
    // Bound the number of DOM elements even for newline-heavy inputs.
    const lines = format === "UTF-8" || partial ? null : text.split(/\r\n?|\n/, 5001);
    const canFormat = lines && lines.length <= 5000;
    const size = partial ? "仅显示前 1 MiB" : file.size.toLocaleString() + " 字节";
    let raw = !canFormat;
    const render = () => {
      info.textContent = (raw ? "UTF-8" : format) + " · " + size;
      source.hidden = !canFormat;
      source.textContent = raw ? "返回预览" : "查看原文";
      body.replaceChildren(raw ? el("pre", text) : format === "Diff" ? previewDiff(lines) : previewMarkdown(lines));
      body.scrollTop = 0;
    };
    source.onclick = () => { raw = !raw; render(); };
    render();
  }

  $("preview-open").onclick = () => {
    viewTouched = true;
    toggleInsert(false);
    insertToggle.focus();
    picker.click();
  };
  picker.onchange = async () => {
    const file = picker.files[0];
    picker.value = "";
    if (!file || view !== "chat" || dialog.open) return;
    selected = file;
    $("preview-name").textContent = file.name;
    info.textContent = "正在读取…";
    dialog.showModal();
    if (!file.size) {
      info.textContent = "空文件";
      return;
    }
    try {
      const bytes = new Uint8Array(await file.slice(0, textLimit).arrayBuffer());
      if (selected !== file) return;
      const mime = previewMediaType(bytes, file.name);
      if (mime) showMedia(file, mime);
      else showText(file, bytes);
    } catch {
      if (selected === file) info.textContent = "无法读取文件，请重新选择。";
    }
  };
  $("preview-close").onclick = () => dialog.close();
  dialog.onkeydown = event => event.stopPropagation();
  dialog.onclose = () => {
    selected = null;
    reader?.abort();
    reader = null;
    const media = body.querySelector("audio,video");
    if (media) {
      media.removeAttribute("src");
      media.load();
    }
    body.replaceChildren();
    source.onclick = null;
    source.hidden = true;
    $("preview-name").textContent = info.textContent = "";
    insertToggle.focus();
  };
}
setupFilePreview();

const snippets = {
  idea: "灵感：\n应用场景：\n下一步：",
  plan: "目标：\n时间安排：\n行动步骤：\n1. ",
  meeting: "会议主题：\n参会人：\n讨论要点：\n后续行动：",
  list: "待办清单\n- [ ] ",
  todo: "- [ ] ",
  code: "```\n\n```",
};
for (const button of document.querySelectorAll("[data-insert]")) {
  button.onclick = () => {
    toggleInsert(false);
    const input = $("prompt");
    const kind = button.dataset.insert;
    const text = kind === "date" ? new Date().toLocaleDateString("zh-CN") : snippets[kind];
    // Insert after a selection, keeping all existing draft text intact.
    const start = input.selectionEnd;
    const prefix = start && kind !== "date" && input.value[start - 1] !== "\n" ? "\n" : "";
    const suffix = start < input.value.length && kind !== "date" ? "\n" : "";
    const addition = prefix + text + suffix;
    input.focus();
    if (input.value.length + addition.length > input.maxLength) {
      notify("插入内容会超出字数上限。");
      return;
    }
    input.setRangeText(addition, start, start, "end");
    const offset = ["idea", "meeting", "plan"].includes(kind) ? text.indexOf("\n")
      : kind === "code" ? 4 : text.length;
    const caret = start + prefix.length + offset;
    input.setSelectionRange(caret, caret);
    input.dispatchEvent(new Event("input", {bubbles: true}));
  };
}

for (const b of document.querySelectorAll("[data-view]")) {
  b.onclick = () => show(b.dataset.view);
}

$("new-chat").onclick = () => {
  searchQuery = "";
  $("history-search").value = "";
  if (switchConversation(addConversation(state))) {
    show("chat");
    $("prompt").focus();
  }
};

function filterHistory() {
  searchQuery = $("history-search").value;
  // Filtering should leave the active message nodes, scroll position and
  // native views untouched, even with thousands of saved messages.
  renderHistory();
  updateNavigationLabels();
}
$("history-search").addEventListener("input", filterHistory);

$("history-search").addEventListener("keydown", (e) => {
  if (e.isComposing || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
  if (e.key === "Escape" && e.target.value) {
    e.preventDefault();
    e.stopPropagation();
    e.target.value = "";
    filterHistory();
  } else if (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Enter") {
    const rows = $("history").querySelectorAll(".history-select");
    if (!rows.length) return;
    e.preventDefault();
    if (e.key === "Enter") {
      if (!e.repeat) rows[0].click();
    } else {
      rows[e.key === "ArrowUp" ? rows.length - 1 : 0].focus();
    }
  }
});

$("history").addEventListener("keydown", (e) => {
  if (!e.target.matches(".history-select") || e.isComposing || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
  e.preventDefault();
  const rows = [...$("history").querySelectorAll(".history-select")];
  const next = rows.indexOf(e.target) + (e.key === "ArrowDown" ? 1 : -1);
  (rows[next] ?? $("history-search")).focus();
});

$("composer").onsubmit = (e) => {
  e.preventDefault();
  const p = $("prompt");
  if (!p.value.trim()) {
    notify("请输入消息。");
    return;
  }
  if (commit(appendLocalNote(state, p.value))) {
    p.value = "";
    p.style.height = "";
    p.focus();
    $("messages").lastElementChild?.scrollIntoView({ block: "nearest" });
  }
};

function resizePrompt() {
  if ($("chat").hidden) return;
  const p = $("prompt");
  if (!p.value) {
    p.style.height = "";
    return;
  }
  p.style.height = "auto";
  p.style.height = Math.min(p.scrollHeight, window.innerHeight * 0.36) + "px";
}
$("prompt").addEventListener("input", resizePrompt);

$("prompt").addEventListener("keydown", (e) => {
  if (e.isComposing) return;
  if (e.key === "Enter" && (e.ctrlKey || e.metaKey || !e.shiftKey)) {
    e.preventDefault();
    $("composer").requestSubmit();
  }
});

$("task-form").onsubmit = (e) => {
  e.preventDefault();
  const t = $("task-title");
  const o = $("task-owner");
  if (!t.value.trim()) {
    notify("请输入任务名称。");
    return;
  }
  if (commit(addTask(state, t.value, o.value))) {
    t.value = "";
    o.value = "";
    t.focus();
  }
};

$("theme").onchange = (e) => {
  if (!commit(changeTheme(state, e.target.value))) e.target.value = state.theme;
};

$("theme-toggle").onclick = () => {
  const next = resolvedTheme(state.theme) === "dark" ? "light" : "dark";
  commit(changeTheme(state, next));
};

$("export").onclick = () => {
  const url = URL.createObjectURL(
    new Blob([JSON.stringify(state, null, 2)], { type: "application/json" })
  );
  const a = el("a");
  a.href = url;
  a.download = "pixh-workspace.json";
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  notify(readable ? "已生成浏览器本地记录导出文件（不含原生数据）。" : "已生成当前内存记录导出文件（不含无法读取的原始记录或原生数据）。");
};

if (!bridge) {
  document.documentElement.setAttribute("data-offline", "");
  $("native-welcome").textContent = "工作区对话";
  $("offline-help").hidden = false;
}
transcriptView=createTranscriptView();
teamCatalogView=createTeamCatalogView();
providerView=createProviderView();
purgeView=createPurgeView();
render();
show(view, false);
if (bridge) refreshNative(true);
