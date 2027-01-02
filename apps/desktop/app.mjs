import {renderMarkdown} from "./markdown.mjs";
import {manualTaskMutable} from "./team-manual-lifecycle.mjs";
import { createBridge, cancellationAllowed, queueAllowed, workspaceManagementAllowed, workspaceTitle, selectAllowed, transcriptScope, transcriptText, transcriptTextBytes, teamCatalogScope, teamCatalogIndex, teamEditPayload, activeModelProfile, providerCredentialIssue, providerInputIssue, teamMemberBindingReadback, teamActionScope, teamWaveScope, teamRunContinuity, projectTaskScope, nativeLspScope, projectScope, projectAccessMode, projectComponents, pluginChangeSpec, pluginApplyReadback, pluginErrorKind } from "./bridge.mjs";
import {
  validateWorkspace,
  createWorkspace,
  readLocal,
  writeLocal,
  addConversation,
  selectConversation,
  renameConversation,
  forkConversation,
  branchTree,
  piSessionPreview,
  deleteConversation,
  filterConversations,
  toggleConversationPin,
  appendLocalNote,
  updateLocalNote,
  deleteLocalNote,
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
let taskFilter = "all";
const bridge = createBridge(window.pixhHost ?? window.__TAURI__?.core);
let snapshot = null;
let bridgeBusy = false;
let bridgeUncertain = false;
let waveAdmissionUncertain = false;
let projectTaskOutcomeUncertain = false;
let nativeFocus = null;
let workspaceTitleDraft = "";
let workspaceChoice = null;
let transcriptView, teamCatalogView, providerView, purgeView, nativeHistoryView, commandPalette, projectView;
let syncChatScrollBottom, syncTranscriptScrollBottom, syncProviderPresets, syncPurgeTemplates, syncModeStrip, syncSettingsStatus;
let modelDiscoveryView, pluginManagementView, projectTaskView, nativeLspView;
const viewComposerDrafts = new Map();
let providers; // undefined: not read; null: unavailable; otherwise validated native metadata
// The host projects actual live actor ownership. A lost batch submission
// remains unresolved in this renderer even after general snapshot reads.
// No generic run phase is treated as proof of batch ownership.
function waveConflict(s=snapshot){
  return s?.capabilities?.teamWaveMutationBlocked===true||
    (typeof waveAdmissionUncertain!=="undefined"&&waveAdmissionUncertain);
}
function c5Mode(s=snapshot){return s?.capabilities?.storageCompatibleV7ProjectInitial===true;}
function c5Conflict(s=snapshot){
  return s?.capabilities?.projectTaskMutationBlocked===true||
    (typeof projectTaskOutcomeUncertain!=="undefined"&&projectTaskOutcomeUncertain);
}
function c5ProfileBlocked(s=snapshot){return c5Mode(s)&&(c5Conflict(s)||s?.capabilities?.projectTaskSetupAllowed!==true);}
function c5Reactivation(s=snapshot){return c5Mode(s)&&s?.capabilities?.projectTaskReactivationAllowed===true&&!c5Conflict(s);}
function c5ProviderReadBlocked(s=snapshot){return c5ProfileBlocked(s)&&!c5Reactivation(s);}
function c5TeamBlocked(s=snapshot){return c5Mode(s)&&(c5Conflict(s)||s?.capabilities?.projectTaskRunIdle!==true);}
async function readProviders(s=snapshot){
  if(s?.capabilities?.teamWaveMutationBlocked===true||c5ProviderReadBlocked(s))return null; // keep previous display, never open catalog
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

function uiIcon(icon) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "#" + icon + "-icon");
  svg.append(use);
  return svg;
}

function iconButton(icon, label, className) {
  const button = el("button", undefined, className);
  button.type = "button";
  button.title = label;
  button.append(uiIcon(icon), el("span", label, "sr-only"));
  return button;
}

function copyMessageText(text, button) {
  const write = navigator.clipboard?.writeText;
  if (typeof write !== "function") {
    notify("当前环境无法访问剪贴板。");
    return;
  }
  const originalLabel = button.dataset.copyLabel || button.textContent || "复制";
  button.dataset.copyLabel = originalLabel;
  Promise.resolve()
    .then(() => write.call(navigator.clipboard, text))
    .then(() => {
      const icon = button.querySelector("use");
      if (icon) icon.setAttribute("href", "#check-icon");
      else button.textContent = "已复制";
      notify("已复制消息内容。");
      setTimeout(() => {
        if (!button.isConnected) return;
        if (icon) icon.setAttribute("href", "#copy-icon");
        else button.textContent = originalLabel;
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

function messageTextNodes(article) {
  const body=article.firstChild;
  if(body?.nodeType===Node.TEXT_NODE)return [body];
  if(!body?.classList?.contains("markdown-body"))return [];
  const walker=document.createTreeWalker(body,NodeFilter.SHOW_TEXT,{
    acceptNode(node){return node.parentElement?.closest(".markdown-code-bar")?NodeFilter.FILTER_REJECT:NodeFilter.FILTER_ACCEPT}
  });
  const nodes=[];while(walker.nextNode())nodes.push(walker.currentNode);return nodes;
}
function appendMessageMeta(article, label, text, onQuote) {
  // Plain-text messages keep article.firstChild as original text; keep <small> text
  // exact so native transcript observers match without DOM drift.
  const meta = el("div", undefined, "message-meta");
  const copy = iconButton("copy", "复制", "copy-btn");
  copy.setAttribute("aria-label", "复制消息");
  copy.onclick = () => copyMessageText(text, copy);
  const quote = iconButton("quote", "引用", "copy-btn quote-btn");
  quote.title = "引用选中的文字或整条消息到输入框";
  // Keep a mouse selection intact until the click reads it.
  quote.onmousedown = event => event.preventDefault();
  quote.onclick = () => {
    if (!article.isConnected) return;
    const selection = window.getSelection();
    const nodes=messageTextNodes(article);
    const selectedHere=selection&&!selection.isCollapsed&&selection.rangeCount===1&&
      nodes.includes(selection.anchorNode)&&nodes.includes(selection.focusNode)&&
      ![...article.querySelectorAll(".markdown-code-bar")].some(bar=>selection.getRangeAt(0).intersectsNode(bar));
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
  if (restoreFocus) $(open ? ($("native-history").hidden ? "new-chat" : "native-history-search") : "open-nav").focus();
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
        for (const node of messageTextNodes(item)) {
          const start=node.data.search(pattern);
          if(start!==-1){hits.push({node,start,length:query.length});break}
        }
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
    if (toggle.hidden || navOpen() || commandPalette?.isOpen() || e.defaultPrevented || e.isComposing || e.altKey || e.shiftKey) return;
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
  $("new-label").textContent = native ? "新建笔记" : "新对话";
  $("history-label").textContent = native ? "笔记历史" : "对话历史";
  $("search-label").textContent = $("history-search").placeholder = native ? "搜索笔记" : "搜索对话";
  $("history-label").hidden = !state.conversations.length && !searchQuery.trim();
  const empty = $("history").querySelector(".history-empty");
  if (empty) {
    empty.textContent = native ? "没有匹配的笔记。" : "没有匹配的对话。";
  }
  $("heading").textContent={chat:native?"本地笔记":"对话","native-chat":$("native-label").textContent,team:"团队任务",settings:"设置"}[view];
}
function show(next, focus = true) {
  if(focus)viewTouched=true;
  const previousView = view;
  if(previousView==="settings"&&next!=="settings")providerView?.discardDraftCredentials();
  const promptInput = $("prompt");
  if (previousView === "chat" && next !== "chat" && promptInput) {
    if (promptInput.value) {
      viewComposerDrafts.set("chat", {
        conversationId: state.active,
        value: promptInput.value,
        selectionStart: promptInput.selectionStart,
        selectionEnd: promptInput.selectionEnd,
      });
    } else {
      viewComposerDrafts.delete("chat");
    }
  }
  view = next;
  for (const b of document.querySelectorAll("[data-view]")) {
    if (b.getAttribute("data-view") === next) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  }
  for (const p of document.querySelectorAll("[data-panel]")) {
    p.hidden = p.id !== next;
  }
  if (next === "chat") {
    const saved = viewComposerDrafts.get("chat");
    if (saved && saved.conversationId === state.active && promptInput && !promptInput.value) {
      promptInput.value = saved.value;
      if (typeof saved.selectionStart === "number" && typeof saved.selectionEnd === "number") {
        promptInput.setSelectionRange(saved.selectionStart, saved.selectionEnd);
      }
    }
    viewComposerDrafts.delete("chat");
    resizePrompt();
  }
  updateNavigationLabels();
  closeNav(false);
  nativeHistoryView?.update();
  transcriptView?.update();
  projectView?.update();
  syncMessageFind();
  syncChatScrollBottom?.();
  syncTranscriptScrollBottom?.();
  teamCatalogView?.update();
  if(typeof projectTaskView!=="undefined")projectTaskView?.update();
  providerView?.update();
  if(typeof modelDiscoveryView!=="undefined")modelDiscoveryView?.update();
  if(typeof pluginManagementView!=="undefined")pluginManagementView?.update();
  if(typeof nativeLspView!=="undefined")nativeLspView?.update();
  purgeView?.update();
  syncProviderPresets?.();
  syncPurgeTemplates?.();
  syncModeStrip?.();
  syncSettingsStatus?.();
  if(next==="settings"&&bridge&&!bridgeBusy){
    purgeView?.refresh();
    if(providers===undefined&&!waveConflict()&&!c5ProviderReadBlocked())providerView?.refresh();
  }
  if (focus) $("main").focus();
}

// Explicit page navigation should open the actual native conversation, not
// just show a stale pane. History rows and Settings' return action already
// perform their own scoped refresh; this is for the generic nav and palette.
function openNativeChatPage(){
  show("native-chat");
  transcriptView?.readOnEntry();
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

function editLocalMessage(article, conversationId, message, opener) {
  const previous = [...article.childNodes];
  const form = el("form", undefined, "message-editor");
  const field = el("textarea");
  field.maxLength = 20000;
  field.rows = Math.min(10, Math.max(3, message.text.split("\n").length));
  field.value = message.text;
  field.setAttribute("aria-label", "编辑消息内容");
  const save = el("button", "保存", "primary copy-btn");
  save.type = "submit";
  const cancel = el("button", "取消", "copy-btn");
  cancel.type = "button";
  const actions = el("div", undefined, "message-editor-actions");
  actions.append(cancel, save);
  const restore = () => {
    article.replaceChildren(...previous);
    if (opener.isConnected) opener.focus();
  };
  cancel.onclick = restore;
  form.onkeydown = (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      restore();
    } else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      form.requestSubmit();
    }
  };
  form.onsubmit = (event) => {
    event.preventDefault();
    if (!field.value.trim()) {
      notify("请输入消息。");
      field.focus();
      return;
    }
    if (!commit(updateLocalNote(state, conversationId, message.id, field.value))) {
      field.focus();
      return;
    }
    const updated = [...$("messages").children].find(node => node.dataset.messageId === message.id);
    (updated?.querySelector(".message-edit") ?? $("prompt")).focus();
  };
  form.append(field, actions);
  article.replaceChildren(form);
  field.focus();
  field.setSelectionRange(field.value.length, field.value.length);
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
      openBtn.title = c.title;
      openBtn.setAttribute("aria-label", "打开对话 " + accessibleTitle);
      if (c.id === state.active) openBtn.setAttribute("aria-current", "true");
      openBtn.onclick = () => {
        if (switchConversation(selectConversation(state, c.id))) show("chat");
      };

      const pin = iconButton("pin", "置顶", "history-action history-pin");
      pin.title = c.pinned ? "取消置顶" : "置顶";
      pin.setAttribute("aria-label", "置顶对话 " + accessibleTitle);
      pin.setAttribute("aria-pressed", String(!!c.pinned));
      pin.onclick = () => {
        if (commit(toggleConversationPin(state, c.id))) focusHistoryRow(c.id, ".history-pin");
      };

      const rename = iconButton("pencil", "重命名", "history-action history-rename");
      rename.setAttribute("aria-label", "重命名对话 " + accessibleTitle);
      rename.onclick = () => editHistoryTitle(li, c, rename);

      const delBtn = iconButton("trash", "删除对话", "history-action history-delete");
      delBtn.setAttribute("aria-label", "删除对话 " + accessibleTitle);
      delBtn.onclick = () => {
        if (!switchConversation(deleteConversation(state, c.id))) return;
        noteDrafts.delete(c.id);
        // The original focused button was removed. Keep keyboard navigation
        // inside the history list, or return to search when no rows remain.
        const remaining = history.querySelectorAll(".history-select");
        const next = remaining[Math.min(index, remaining.length - 1)];
        (next ?? $("history-search")).focus();
      };

      li.append(openBtn, rename, delBtn, pin);
      history.append(li);
    }
  }
}

function renderBranches() {
  const menu = $("branch-choice");
  const rows = branchTree(state);
  $("branch-nav").hidden = rows.length < 2;
  menu.replaceChildren();
  if (rows.length < 2) return;
  for (const [index, {conversation, depth}] of rows.entries()) {
    const prefix = depth ? "　".repeat(Math.min(depth, 5)) + "↳ " + index + " · " : "原对话 · ";
    const option = el("option", prefix + conversation.title);
    option.value = conversation.id;
    option.selected = conversation.id === state.active;
    menu.append(option);
  }
  menu.onchange = () => {
    if (!switchConversation(selectConversation(state, menu.value))) menu.value = state.active;
  };
}

function render() {
  renderHistory();
  renderBranches();
  const conversation = state.conversations.find((c) => c.id === state.active);
  const messages = $("messages");
  messages.replaceChildren();
  const isEmpty = !conversation?.messages.length;
  $("chat").dataset.empty = isEmpty ? "true" : "false";

  if (!isEmpty) {
    for (const [index, m] of conversation.messages.entries()) {
      const item = el("article", undefined, "message");
      item.dataset.messageId = m.id;
      const markdown = renderMarkdown(document, m.text, copyMessageText);
      if (markdown) item.append(markdown); else item.textContent = m.text;
      appendMessageMeta(item, "我的记录 · 未发送给模型", m.text, text => {
        if (view === "chat") insertQuote($("prompt"), text);
      });
      const refillBtn = iconButton("retry", "填入重试", "copy-btn message-refill");
      refillBtn.title = "填入输入框重新编辑或重发（不会自动提交）";
      refillBtn.setAttribute("aria-label", "填入重试第 " + (index + 1) + " 条消息");
      refillBtn.onclick = () => {
        const input = $("prompt");
        input.value = m.text;
        resizePrompt();
        input.focus();
        input.setSelectionRange(input.value.length, input.value.length);
        notify("已填入输入框，请核对后再提交。");
      };
      const editBtn = iconButton("pencil", "编辑", "copy-btn message-edit");
      editBtn.title = "编辑这条本地记录";
      editBtn.setAttribute("aria-label", "编辑第 " + (index + 1) + " 条消息");
      editBtn.onclick = () => editLocalMessage(item, conversation.id, m, editBtn);
      const delBtn = iconButton("trash", "删除", "copy-btn message-delete");
      delBtn.title = "删除这条本地记录";
      delBtn.setAttribute("aria-label", "删除第 " + (index + 1) + " 条消息");
      delBtn.onclick = () => {
        if (!commit(deleteLocalNote(state, conversation.id, m.id))) return;
        const remaining = messages.querySelectorAll(".message-delete");
        const next = remaining[Math.min(index, remaining.length - 1)];
        (next ?? $("prompt")).focus();
      };
      const fork = iconButton("branch", "分支", "copy-btn");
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
      item.querySelector(".message-meta").append(refillBtn, editBtn, fork, delBtn);
      messages.append(item);
    }
  }

  const list = $("task-list");
  const filters = $("task-filters");
  list.replaceChildren();
  filters.replaceChildren();
  const statusLabels = { all: "全部", todo: "待办", doing: "进行中", done: "已完成" };
  const statusCounts = { all: state.tasks.length, todo: 0, doing: 0, done: 0 };
  for (const task of state.tasks) statusCounts[task.status]++;
  const completed = statusCounts.done;
  $("task-progress").textContent = state.tasks.length ? "已完成 " + completed + " / " + state.tasks.length : "";
  filters.hidden = !state.tasks.length;
  if (state.tasks.length) {
    for (const status of ["all", ...TASK_STATES]) {
      const btn = el("button", statusLabels[status] + " (" + statusCounts[status] + ")", "task-filter-btn");
      btn.type = "button";
      btn.dataset.filter = status;
      btn.setAttribute("aria-pressed", String(taskFilter === status));
      btn.onclick = () => {
        taskFilter = status;
        render();
        [...filters.querySelectorAll(".task-filter-btn")].find(x => x.dataset.filter === status)?.focus();
      };
      filters.append(btn);
    }
  }
  const visibleTasks = taskFilter === "all" ? state.tasks : state.tasks.filter(t => t.status === taskFilter);
  if (!visibleTasks.length) {
    const empty = el("p", state.tasks.length ? "当前筛选下暂无任务" : "暂无任务", "section-hint");
    empty.prepend(uiIcon("checklist"));
    list.append(empty);
  }
  const taskLabels = state.tasks.map((t) => t.title + " · " + (t.owner || "未分配"));
  const taskCounts = new Map();
  for (const label of taskLabels) taskCounts.set(label, (taskCounts.get(label) ?? 0) + 1);
  const taskSeen = new Map();
  const accessibleByTaskId = new Map();
  for (const [index, t] of state.tasks.entries()) {
    const baseLabel = taskLabels[index];
    const ordinal = (taskSeen.get(baseLabel) ?? 0) + 1;
    taskSeen.set(baseLabel, ordinal);
    accessibleByTaskId.set(t.id, taskCounts.get(baseLabel) > 1
      ? baseLabel + "（同名任务 " + ordinal + "/" + taskCounts.get(baseLabel) + "）"
      : baseLabel);
  }
  for (const [index, t] of visibleTasks.entries()) {
    const accessibleLabel = accessibleByTaskId.get(t.id);
    const card = el("article", undefined, "task");
    card.dataset.status = t.status;
    const desc = el("div");
    desc.append(el("strong", t.title), el("p", t.owner || "未分配负责人"));
    const select = el("select");
    select.dataset.taskId = t.id;
    select.setAttribute("aria-label", "任务状态：" + accessibleLabel);
    for (const status of TASK_STATES) {
      const o = el("option", statusLabels[status]);
      o.value = status;
      select.append(o);
    }
    select.value = t.status;
    select.onchange = () => {
      const old = t.status;
      if (!commit(setTaskStatus(state, t.id, select.value))) select.value = old;
      else {
        const same = [...list.querySelectorAll("select")].find((x) => x.dataset.taskId === t.id);
        const activeFilterBtn = [...filters.querySelectorAll(".task-filter-btn")].find(x => x.dataset.filter === taskFilter);
        (same ?? list.querySelector("select") ?? activeFilterBtn ?? $("task-title")).focus();
      }
    };
    const delBtn = iconButton("trash", "删除任务", "task-delete icon-btn");
    delBtn.setAttribute("aria-label", "删除任务：" + accessibleLabel);
    delBtn.onclick = () => {
      if (!commit(deleteTask(state, t.id))) return;
      const remaining = list.querySelectorAll(".task-delete");
      const next = remaining[Math.min(index, remaining.length - 1)];
      const activeFilterBtn = !filters.hidden ? [...filters.querySelectorAll(".task-filter-btn")].find(x => x.dataset.filter === taskFilter) : null;
      (next ?? activeFilterBtn ?? $("task-title")).focus();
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
  nativeHistoryView?.update();
  transcriptView?.update();
  projectView?.update();
  syncMessageFind();
  teamCatalogView?.update();
  if(typeof projectTaskView!=="undefined")projectTaskView?.update();
  providerView?.update();
  if(typeof modelDiscoveryView!=="undefined")modelDiscoveryView?.update();
  if(typeof pluginManagementView!=="undefined")pluginManagementView?.update();
  if(typeof nativeLspView!=="undefined")nativeLspView?.update();
  purgeView?.update();
  syncProviderPresets?.();
  syncPurgeTemplates?.();
  syncModeStrip?.();
  syncSettingsStatus?.();
  commandPalette?.update();
  const panel=$("native-teams"),hadFocus=panel.contains(document.activeElement);
  if(hadFocus&&document.activeElement.dataset.nativeAction)nativeFocus=document.activeElement.dataset.nativeAction;
  panel.replaceChildren();panel.setAttribute("aria-busy",String(bridgeBusy));
  panel.append(el("p",c5Mode()?"当前为专用项目任务存储模式。普通工作区创建、切换及队列变更不可用。":waveConflict()?"团队批次尚未确认结束；原生工作区切换、创建及普通任务变更暂不可用。":!bridge?"请在 Pixh 桌面端管理工作区和团队运行。":bridgeBusy?"正在等待原生服务…":bridgeUncertain?"上一操作结果不确定。请刷新状态，系统不会自动重试。":!snapshot?"尚未取得有效原生状态。":snapshot.capabilities.teams?(snapshot.capabilities.runtime?"原生状态已读取。":"原生任务队列可用；尚未连接执行运行时。"):snapshot.capabilities.workspaces===true?"原生工作区可用；当前服务未提供团队执行能力。":"服务未提供团队执行能力。"));
  if(!bridge)return;
  function action(label,key,enabled,handler){const b=el("button",label);b.dataset.nativeAction=key;b.type="button";b.disabled=!enabled||bridgeBusy;b.onclick=handler;return b}
  const controls=el("div",undefined,"native-controls");
  const refresh=action("刷新原生状态","refresh",true,refreshNative);controls.append(refresh);
  if(snapshot){
    const target=snapshot.workspaces.find(w=>w.id===snapshot.selectedWorkspaceId);
    if(target)controls.append(el("p","当前工作区："+target.title+" · #"+target.id));
    controls.append(action("加入原生任务队列","queue",!waveConflict()&&!bridgeUncertain&&queueAllowed(snapshot),()=>mutateNative("queue")));
  }
  panel.append(controls);
  if(snapshot)renderWorkspaceControls(panel,snapshot);
  if(snapshot)for(const r of snapshot.runs){
    const card=el("article",undefined,"task"),info=el("div");info.append(el("strong",snapshot.workspaces.find(w=>w.id===r.workspaceId)?.title??""),el("p","运行 #"+r.id+" · "+({queued:"排队中","dispatch-uncertain":"调度结果不确定",running:"运行中",stopping:"正在停止",closed:"已关闭"}[r.phase])+" · "+({none:"无结果",unreviewed:"待审核",accepted:"已接受",rejected:"已拒绝"}[r.resultState])));
    const button=action(r.cancelRequested?"已请求取消":"请求取消","cancel:"+r.id,!waveConflict()&&!bridgeUncertain&&cancellationAllowed(snapshot,r),()=>mutateNative("cancel",r.id));button.setAttribute("aria-label",(r.cancelRequested?"已请求取消":"请求取消")+" · 运行 #"+r.id);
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
    area.append(el("p",c5Mode(s)?"专用项目任务模式仅使用现有选定工作区，不支持创建或切换。":"服务未提供原生工作区管理能力。"));panel.append(area);return;
  }
  const locked=bridgeBusy||bridgeUncertain||waveConflict();
  const choose=el("select");choose.id="native-workspace-choice";choose.dataset.nativeAction="workspace-choice";choose.disabled=locked;
  const placeholder=el("option","请选择工作区");placeholder.value="";choose.append(placeholder);
  for(const w of s.workspaces){const option=el("option",w.title+" · #"+w.id);option.value=w.id;choose.append(option)}
  if(!s.workspaces.some(w=>w.id===workspaceChoice))workspaceChoice=s.selectedWorkspaceId;
  choose.value=workspaceChoice??"";
  const pickLabel=el("label","选择目标工作区");pickLabel.htmlFor=choose.id;area.append(pickLabel,choose);
  const pick=el("button","切换原生工作区");pick.type="button";pick.dataset.nativeAction="workspace-select";pick.disabled=locked||!selectAllowed(s,workspaceChoice);
  choose.onchange=()=>{workspaceChoice=choose.value||null;pick.disabled=locked||!selectAllowed(s,workspaceChoice)};
  pick.onclick=()=>{if(!snapshot||waveConflict()||!selectAllowed(snapshot,workspaceChoice))return;const target=workspaceChoice;return nativeOperation(()=>bridge.selectWorkspace(snapshot,target),{mutation:true,label:"切换工作区",afterSuccess:()=>{workspaceChoice=snapshot.selectedWorkspaceId}})};
  area.append(pick);
  const form=el("form",undefined,"native-workspace-create");
  const field=el("input");field.id="native-workspace-title";field.dataset.nativeAction="workspace-title";field.maxLength=256;field.required=true;field.value=workspaceTitleDraft;field.disabled=locked;
  const label=el("label","新工作区名称");label.htmlFor=field.id;
  const submit=el("button","创建原生工作区");submit.type="submit";submit.dataset.nativeAction="workspace-create";
  const update=()=>{workspaceTitleDraft=field.value;try{workspaceTitle(workspaceTitleDraft);submit.disabled=locked}catch{submit.disabled=true}};
  field.oninput=update;update();form.append(label,field,submit);
  form.onsubmit=e=>{e.preventDefault();if(!snapshot||locked||waveConflict()||!workspaceManagementAllowed(snapshot)||bridgeBusy||bridgeUncertain)return;let title;try{title=workspaceTitle(workspaceTitleDraft)}catch{notify("请输入有效的工作区名称。");return}return nativeOperation(()=>bridge.createWorkspace(snapshot,title),{mutation:true,label:"创建工作区",afterSuccess:()=>{workspaceTitleDraft="";workspaceChoice=snapshot.selectedWorkspaceId}})};
  area.append(form);panel.append(area);
}
/** Retain keyboard continuity across an actual native operation that
 * disables/recreates its initiating controls. Never reclaim focus after
 * the user has deliberately moved to another element or view. */
function nativeActionFocus(panel){
  const origin=document.activeElement;
  if(!origin?.id||!panel?.contains(origin))return {current:()=>false,finish(){}};
  const originView=view;
  let moved=false;
  const onFocus=event=>{if(event.target!==origin&&event.target!==document.body)moved=true;};
  document.addEventListener("focusin",onFocus);
  const visible=node=>!!node&&node.isConnected&&!node.disabled&&node.getClientRects().length>0;
  const current=()=>!moved&&view===originView&&visible(panel)&&
    (document.activeElement===origin||document.activeElement===document.body);
  return {
    current,
    finish(fallback,allow=true){
      document.removeEventListener("focusin",onFocus);
      if(!allow||!current())return;
      // The same ID can be recreated after a readback. Never choose a
      // different destructive action merely because the old row vanished.
      const replacement=$(origin.id);
      if(visible(replacement)&&panel.contains(replacement))replacement.focus();
      else if(visible(fallback)&&panel.contains(fallback))fallback.focus();
    }
  };
}
async function nativeOperation(work,{mutation=false,label="原生状态",afterSuccess}={}){
  if(!bridge||bridgeBusy||(mutation&&(bridgeUncertain||c5Conflict())))return;
  bridgeBusy=true;renderNative();
  try{snapshot=await work();bridgeUncertain=false;afterSuccess?.();$("connection").textContent=snapshot?"原生状态已读取":"原生状态未确认";if(mutation&&snapshot)notify("原生状态已刷新，请以任务状态为准。")}
  catch{if(mutation){bridgeUncertain=true;notify(label+"结果未确认，不自动重试。")}else{snapshot=null;$("connection").textContent="原生状态未确认"}}
  finally{bridgeBusy=false;renderNative()}
}
/** Native sidebar: each workspace owns exactly one durable chat/team scope.
 * Local browser notes remain independent; never infer native IDs from names. */
function createNativeHistoryView(){
  const area=$("native-history"),title=$("native-history-title"),search=$("native-history-search"),list=$("native-history-list"),create=$("native-history-create"),submit=$("native-history-submit"),status=$("native-history-status");
  let pending=null,message="",lastRender=null;
  const available=s=>s?.capabilities?.modelSetup===true&&s.capabilities.transcript===true&&s.capabilities.workspaces===true;
  const navigationLocked=()=>bridgeBusy||bridgeUncertain;
  const locked=()=>navigationLocked()||c5Mode()||waveConflict()||!!transcriptView?.hasActiveModel()||!!snapshot?.runs.some(r=>r.phase!=="closed");
  const matching=s=>s.workspaces.filter(w=>w.title.toLocaleLowerCase().includes(search.value.trim().toLocaleLowerCase())).slice().reverse();
  function update(){
    const s=snapshot;area.hidden=!available(s);
    if(area.hidden){$("sidebar").removeAttribute("data-native-history");return}
    $("sidebar").setAttribute("data-native-history","");
    const lockedNow=locked();
    title.disabled=lockedNow||!!pending;search.disabled=false;
    try{workspaceTitle(title.value);submit.disabled=lockedNow||!!pending||s.workspaces.length>=1000}catch{submit.disabled=true}
    status.textContent=pending?"新建工作区结果尚未核验。只读取历史，不会重复创建。":message||"每个工作区有独立的原生对话和团队记录。";
    const signature=[s,search.value,navigationLocked(),waveConflict(),view];
    if(lastRender?.every((v,i)=>v===signature[i]))return;
    lastRender=signature;
    const focused=list.contains(document.activeElement)?document.activeElement.id:null;
    list.replaceChildren();
    const visible=matching(s);
    if(!visible.length)list.append(el("li",search.value.trim()?"没有匹配的工作区名称。":"暂无工作区对话","history-empty"));
    for(const w of visible){
      const row=el("li",undefined,"history-row"),button=el("button",w.title,"history-select");
      button.type="button";button.id="native-history-open-"+w.id;button.title=w.title;
      button.setAttribute("aria-label","打开工作区对话 "+w.title+" · #"+w.id);
      if(w.id===s.selectedWorkspaceId&&view==="native-chat"){row.dataset.active="true";button.setAttribute("aria-current","true")}
      button.disabled=navigationLocked()||((c5Mode()||waveConflict()||c5Conflict())&&w.id!==s.selectedWorkspaceId);button.onclick=()=>open(w.id,w.workspaceEpoch);row.append(button);list.append(row);
    }
    if(focused){const next=$(focused);if(next&&!next.disabled)next.focus();else search.focus()}
  }
  async function open(id,epoch){
    const s=snapshot;
    if(!available(s)||navigationLocked()||((waveConflict()||c5Mode()||c5Conflict())&&s.selectedWorkspaceId!==id)||!s.workspaces.some(w=>w.id===id&&w.workspaceEpoch===epoch))return;
    if(s.selectedWorkspaceId!==id){
      await nativeOperation(()=>bridge.selectWorkspace(s,id),{mutation:true,label:"打开工作区对话"});
      if(bridgeUncertain||snapshot?.selectedWorkspaceId!==id||!snapshot.workspaces.some(w=>w.id===id&&w.workspaceEpoch===epoch))return;
    }
    show("native-chat");await transcriptView?.refresh();
  }
  search.oninput=update;
  search.onkeydown=e=>{if(e.key==="Escape"&&search.value){e.stopPropagation();search.value="";update()}};
  title.oninput=update;
  create.onsubmit=async e=>{
    e.preventDefault();
    const s=snapshot;
    if(!available(s)||locked()||pending||submit.disabled)return;
    let name;try{name=workspaceTitle(title.value)}catch{return}
    pending={before:s,name};message="";
    let created=null;
    await nativeOperation(async()=>{
      created=await bridge.createWorkspaceForChat(s,name);
      pending=null;title.value="新对话";
      // Creation is confirmed independently. Even if selection is uncertain,
      // retain the actual newly created scope; never create it twice.
      snapshot=created.snapshot;
      message="工作区已创建，请打开其原生对话。";
      return bridge.selectWorkspace(created.snapshot,created.workspace.id);
    },{mutation:true,label:"新建工作区对话"});
    if(created&&!bridgeUncertain&&snapshot?.selectedWorkspaceId===created.workspace.id){
      message="";show("native-chat");await transcriptView?.refresh();
    }
  };
  $("native-history-refresh").onclick=async()=>{
    if(!bridge||bridgeBusy)return;
    await nativeOperation(async()=>{
      const next=await bridge.snapshot();
      if(pending){
        const known=new Map(pending.before.workspaces.map(w=>[w.id,w]));
        const added=next.workspaces.filter(w=>!known.has(w.id));
        if(next.revision===pending.before.revision+1&&next.workspaces.length===known.size+1&&added.length===1&&added[0].title===pending.name&&next.selectedWorkspaceId===pending.before.selectedWorkspaceId&&next.workspaces.every(w=>!known.has(w.id)||(known.get(w.id).workspaceEpoch===w.workspaceEpoch&&known.get(w.id).title===w.title))){
          // Readback establishes one new row; do not automatically select or
          // attribute any additional revisions to the lost acknowledgement.
          pending=null;title.value="新对话";message="发现新的工作区记录，请手动打开核对。";
        }
      }
      return next;
    });
  };
  return {update,open};
}
/** Navigation only. The palette projects real local rows and native scopes;
 * it never creates an agent, calls a model, or confirms a native mutation. */
function createCommandPalette(){
  const dialog=$("command-palette"),trigger=$("command-palette-open"),query=$("command-query"),list=$("command-results"),status=$("command-status");
  let origin=null,visible=[],selected=null;
  const available=()=>typeof dialog.showModal==="function";
  const nativeAvailable=()=>snapshot?.capabilities?.modelSetup===true&&snapshot.capabilities.transcript===true&&workspaceManagementAllowed(snapshot)&&!bridgeBusy&&!bridgeUncertain;
  function entries(){
    const rows=[],add=(key,title,group,action,keywords="")=>rows.push({key,title,group,action,keywords});
    const native=snapshot?.capabilities?.modelSetup===true;
    add("view:chat",native?"本地笔记":"对话","页面",()=>show("chat"),"chat notes");
    add("view:native","工作区对话","页面",openNativeChatPage,"workspace chat");
    add("view:team","团队任务","页面",()=>show("team"),"team tasks");
    add("view:settings","设置","页面",()=>show("settings"),"settings");
    if(snapshot?.capabilities?.piSession===true)
      add("view:pi","连接本机 pi","快捷操作",()=>$("pi-open").click(),"本机终端 pi session");
    if(native)add("view:models","模型配置","页面",()=>{show("settings");if(typeof syncSettingsStatus==="function")syncSettingsStatus("providers");$("provider-refresh").focus()},"model provider");
    if(snapshot?.capabilities?.teamSetup===true)add("view:team-setup","原生团队设置","页面",()=>{show("team");$("team-setup-refresh").focus()},"team setup");
    if(nativeAvailable())for(const w of snapshot.workspaces){
      if(waveConflict()&&w.id!==snapshot.selectedWorkspaceId)continue;
      // Identity is pinned to a current row, not selected using the title.
      add("native:"+w.id+":"+w.workspaceEpoch,w.title,"工作区 #"+w.id,()=>nativeHistoryView.open(w.id,w.workspaceEpoch),"workspace");
    }
    for(const [i,c] of filterConversations(state.conversations,"").entries()){
      add("note:"+c.id,c.title,"本地笔记 "+(i+1)+(c.pinned?" · 置顶":""),()=>{
        if(state.conversations.some(row=>row.id===c.id)&&switchConversation(selectConversation(state,c.id)))show("chat");
      },"note chat");
    }
    for(const [i,t] of state.tasks.entries()){
      add("task:"+t.id,t.title,"本地任务 "+(i+1),()=>{
        const current=state.tasks.find(row=>row.id===t.id);
        if(!current)return;
        if(taskFilter!=="all"&&current.status!==taskFilter){
          taskFilter="all";
          render();
        }
        show("team");
        [...$("task-list").querySelectorAll("select")].find(x=>x.dataset.taskId===t.id)?.focus();
      },"task");
    }
    add("action:new-chat",native?"新建笔记":"新对话","快捷操作",()=>$("new-chat").click(),"new");
    add("action:toggle-theme",resolvedTheme(state.theme)==="dark"?"切换到浅色外观":"切换到深色外观","快捷操作",()=>$("theme-toggle").click(),"theme appearance dark light");
    return rows;
  }
  const keyOf=s=>s.toLocaleLowerCase().trim();
  const limit=60;
  function update(){
    if(!dialog.open)return;
    const needle=keyOf(query.value);
    const matches=entries().filter(row=>keyOf(row.title+" "+row.group+" "+row.keywords).includes(needle));
    visible=matches.slice(0,limit);
    if(!visible.some(row=>row.key===selected))selected=visible[0]?.key??null;
    list.replaceChildren();
    for(const [i,row] of visible.entries()){
      const option=el("li",undefined,"command-option");
      option.id="command-option-"+i;option.setAttribute("role","option");option.setAttribute("aria-selected",String(row.key===selected));
      option.append(el("span",row.title),el("small",row.group));
      option.onpointerdown=e=>e.preventDefault();
      option.onclick=()=>pick(row.key);
      list.append(option);
    }
    const index=visible.findIndex(row=>row.key===selected);
    if(index<0)query.removeAttribute("aria-activedescendant");
    else query.setAttribute("aria-activedescendant","command-option-"+index);
    status.textContent=matches.length===0?"没有匹配的命令或记录。":matches.length>limit?"显示前 "+limit+" 项，共 "+matches.length+" 项。":matches.length+" 项结果。";
  }
  function choose(delta){
    if(!visible.length)return;
    const current=visible.findIndex(row=>row.key===selected);
    selected=visible[(current+delta+visible.length)%visible.length].key;update();
    $(query.getAttribute("aria-activedescendant"))?.scrollIntoView({block:"nearest"});
  }
  function close(restore=true){
    if(!dialog.open)return;
    dialog.close();query.value="";selected=null;visible=[];list.replaceChildren();query.removeAttribute("aria-activedescendant");
    if(restore){
      const target=origin?.isConnected&&origin.getClientRects().length&&!origin.disabled?origin:trigger;
      target.focus();
    }
    origin=null;
  }
  function pick(key){
    // Rebuild against current authoritative state, not an obsolete rendered row.
    const row=entries().find(item=>item.key===key);
    if(!row||!visible.some(item=>item.key===key)){update();return}
    close(false);try{row.action()}catch{notify("无法打开该记录，请读取当前状态后再试。")}
  }
  function open(){
    if(!available()||dialog.open)return;
    origin=document.activeElement;
    if(navOpen())closeNav(false);
    dialog.showModal();selected=null;query.value="";update();query.focus();
  }
  trigger.hidden=!available();trigger.onclick=open;
  $("command-cancel").onclick=()=>close();
  dialog.addEventListener("cancel",e=>{e.preventDefault();close()});
  query.oninput=()=>{selected=null;update()};
  query.onkeydown=e=>{
    if(e.isComposing)return;
    // A populated search input otherwise consumes Escape before the dialog.
    if(e.key==="Escape"){e.preventDefault();e.stopPropagation();close();return}
    if(e.key==="ArrowDown"||e.key==="ArrowUp"){e.preventDefault();choose(e.key==="ArrowDown"?1:-1)}
    else if(e.key==="Enter"){e.preventDefault();if(selected!==null)pick(selected)}
  };
  return {open,update,isOpen:()=>dialog.open};
}

function mutateNative(kind,id){
  if(!snapshot||bridgeBusy||bridgeUncertain||waveConflict()||c5Mode())return;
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

/** Project files are a volatile read-only disclosure inside the existing
 * native workspace. Nothing is copied to history, localStorage, a composer,
 * a model request or an export. Native picker/consent owns root authority. */
function createProjectView(){
  const panel=$("project-files"),status=$("project-status"),unavailable=$("project-unavailable"),hint=$("project-access-hint"),
    refresh=$("project-refresh"),choose=$("project-choose"),revoke=$("project-revoke"),
    browse=$("project-browse"),up=$("project-up"),root=$("project-root"),where=$("project-location"),list=$("project-list"),
    preview=$("project-preview"),previewTitle=$("project-preview-title"),previewBody=$("project-preview-body");
  let stateKey=null,grant=undefined,components=[],listing=null,readback=null,message="",unknown=false,rendered=null;
  let visibilityEpoch=0,focusTarget=null;
  const metadataOnly=s=>projectAccessMode(s)==="metadata";
  const ownedOnly=s=>projectAccessMode(s)==="owned-area";
  const key=s=>{const scope=projectScope(s);return scope?JSON.stringify([scope.workspaceId,scope.workspaceEpoch,scope.expectedRevision,projectAccessMode(s)]):null};
  const current=()=>projectScope(snapshot);
  const fresh=()=>!!current()&&stateKey===key(snapshot);
  const blocked=()=>bridgeBusy||!panel.open||!fresh()||grant===undefined;
  const mutationBlocked=()=>blocked()||bridgeUncertain||unknown||c5Conflict();
  function clearFiles(){components=[];listing=null;readback=null;focusTarget=null}
  function allowedPath(path,allowEmpty=true){try{projectComponents(path,allowEmpty);return true}catch{return false}}
  function clearState(){grant=undefined;clearFiles();message="";unknown=false;rendered=null}
  function equalGrant(a,b){return a===null?b===null:!!a&&!!b&&Object.keys(a).length===Object.keys(b).length&&Object.keys(a).every(k=>a[k]===b[k])}
  function update(){
    const active=view==="native-chat",scope=current(),nextKey=active?key(snapshot):null;
    if(nextKey!==stateKey){++visibilityEpoch;clearState();stateKey=nextKey;panel.open=false;}
    panel.hidden=!active||!scope;
    unavailable.hidden=!active||!snapshot||!!scope||
      !(snapshot.capabilities.modelSetup===true||snapshot.capabilities.workspaces===true||snapshot.capabilities.projectReadOnly===true||snapshot.capabilities.projectMetadata===true);
    unavailable.textContent=unavailable.hidden?"":projectAccessMode(snapshot)?
      "请先创建或选择原生工作区，再读取项目授权。":"当前桌面版本未提供项目文件只读授权，不会尝试访问文件。";
    const metadata=!!scope&&metadataOnly(snapshot),owned=!!scope&&ownedOnly(snapshot);
    $("project-files-summary").textContent=metadata?"项目文件（仅目录信息）":owned?"项目文件（已有私有项目 · 只读）":"项目文件（只读）";
    hint.textContent=metadata?
      "当前原生能力仅支持授权文件夹、查看名称和类型及文件大小、撤销授权。不支持读取文本或发送文件；不会自动访问，重启后需重新授权。":
      owned?"仅在当前原生工作区，允许从 Pixh 应用私有项目目录中选择一个已有的直接子文件夹。不支持任意本机文件夹，不会自动创建文件夹、更改权限、读取或上传，重启后需重新授权。":
      "仅在当前原生工作区，通过系统选择器授权一个本机文件夹。不会自动读取、上传或加入对话，重启后需重新授权。";
    refresh.disabled=bridgeBusy;
    choose.disabled=mutationBlocked();choose.hidden=grant===undefined;
    revoke.hidden=!grant;revoke.disabled=mutationBlocked()||!grant;
    browse.hidden=!grant;browse.disabled=blocked()||unknown||!grant;
    browse.textContent=metadata?"读取目录信息":"读取文件列表";
    up.hidden=!listing||!components.length;up.disabled=blocked()||unknown||!listing||!components.length;
    root.hidden=up.hidden;root.disabled=up.disabled;
    panel.setAttribute("aria-busy",String(bridgeBusy));
    status.textContent=bridgeBusy?"等待读取原生项目状态…":unknown?"上次授权操作结果未确认，请读取项目状态核对，不会自动重新授权。":message||
      (grant===undefined?"请读取当前工作区的项目授权。":grant===null?
        metadata?"尚未选择文件夹。仅通过系统选择器授权目录信息。":owned?"尚未选择已有私有项目文件夹。仅通过系统选择器授权只读访问。":"尚未选择文件夹。仅通过系统选择器授权本机只读访问。":
        (owned?"已授权私有项目文件夹：":"已授权文件夹：")+grant.displayName+(metadata?"。仅可读取目录信息。":"。点击读取文件列表。"));
    choose.textContent=owned?(grant?"更换已有私有项目文件夹":"选择已有私有项目文件夹"):(grant?"更换文件夹":"选择文件夹");
    if(panel.hidden){list.replaceChildren();previewBody.textContent="";preview.hidden=true;where.textContent="";return}
    const signature=[grant,listing,readback,components,blocked(),unknown,view,metadata,owned];
    if(rendered?.every((v,i)=>v===signature[i]))return;
    rendered=signature;
    const focused=list.contains(document.activeElement)?document.activeElement.dataset.projectEntry:null;
    where.textContent=grant?[grant.displayName,...components].join(" / "):"";
    list.replaceChildren();
    if(listing){
      if(!listing.entries.length)list.append(el("li","没有可读取的条目。","section-hint"));
      // Native list is bounded; folders first is UI-only presentation.
      const ordered=[...listing.entries].sort((a,b)=>Number(b.kind==="directory")-Number(a.kind==="directory"));
      for(const [index,entry] of ordered.entries()){
        const item=el("li");
        if(metadata&&entry.kind==="file"){
          // The metadata-only native host has no text-read command.
          // This is a plain file identity/size row, never a preview action.
          item.append(el("span",entry.name,"project-metadata-file"),el("span",entry.bytes+" 字节 · 仅目录信息","section-hint"));
          list.append(item);continue;
        }
        const control=el("button",entry.kind==="directory"?"打开文件夹："+entry.name:"预览："+entry.name);
        const validRelative=allowedPath([...components,entry.name],false);
        control.type="button";control.id="project-item-"+index;control.dataset.projectEntry=entry.name;
        control.disabled=blocked()||unknown||!validRelative||(entry.kind==="file"&&entry.bytes>1048576);
        control.onclick=()=>openEntry(entry);
        const hint=!validRelative?"路径超出只读访问范围":entry.kind==="directory"?"文件夹":
          entry.bytes>1048576?"超过 1 MiB · 不预览":entry.bytes+" 字节";
        item.append(control,el("span",hint,"section-hint"));
        list.append(item);
      }
      if(listing.excluded)list.append(el("li","已跳过 "+listing.excluded+" 个不允许读取的条目。","section-hint"));
    }
    preview.hidden=metadata||!readback;
    previewTitle.textContent=!metadata&&readback?readback.name+" · "+readback.bytes+" 字节":"";
    previewBody.textContent=metadata?"":readback?.text??"";
    const entryButton=name=>[...list.querySelectorAll("button[data-project-entry]")].find(b=>b.dataset.projectEntry===name);
    if(focusTarget&&!bridgeBusy&&panel.open){
      const target=focusTarget.kind==="location"?where:focusTarget.kind==="preview"?previewBody:entryButton(focusTarget.name);
      focusTarget=null;
      if(target&&!target.disabled&&!target.hidden)target.focus();else if(!browse.disabled&&!browse.hidden)browse.focus();
    }else if(focused&&!bridgeBusy){
      const target=entryButton(focused);if(target&&!target.disabled)target.focus();else if(!browse.disabled&&!browse.hidden)browse.focus();
    }
  }
  async function sameSnapshot(before,expectedEpoch){
    if(visibilityEpoch!==expectedEpoch||view!=="native-chat"||!panel.open)throw Error("project panel changed");
    const actual=await bridge.snapshot();
    if(visibilityEpoch!==expectedEpoch||key(actual)!==key(before)||view!=="native-chat"||!panel.open)throw Error("project scope changed");
    return actual;
  }
  function failRead(prior,next){
    clearFiles();grant=undefined;message="项目读取未完成。请重新读取当前授权；文件可能不可访问、已变更或不是支持的文本。";
    const before=projectScope(prior),after=projectScope(next);
    // A revision-only drift in the same workspace/mode retains the explicit
    // manual refresh notice, never the old grant, listing or text. A change
    // to workspace/epoch/access mode must instead close the old panel.
    if(view==="native-chat"&&stateKey===key(prior)&&before&&after&&before.workspaceId===after.workspaceId&&
      before.workspaceEpoch===after.workspaceEpoch&&projectAccessMode(prior)===projectAccessMode(next))stateKey=key(next);
  }
  async function safeRead(work){
    if(!current()||bridgeBusy||!panel.open)return;
    const prior=snapshot,expectedEpoch=visibilityEpoch,focus=nativeActionFocus(panel);
    return nativeOperation(async()=>{
      try{
        const before=await sameSnapshot(prior,expectedEpoch);
        const result=await work(before);
        const next=await sameSnapshot(before,expectedEpoch);
        stateKey=key(next);result();
        if(!focus.current())focusTarget=null;
        return next;
      }catch{
        const next=await bridge.snapshot();
        failRead(prior,next);
        if(visibilityEpoch!==expectedEpoch)message="项目面板已关闭或切换。上次读取未显示，请重新读取项目授权。";
        return next;
      }
    }).finally(()=>focus.finish(refresh));
  }
  refresh.onclick=()=>safeRead(async before=>{
    const actual=await bridge.projectGrant(before);
    return ()=>{clearFiles();grant=actual;unknown=false;message=actual?metadataOnly(before)?"当前目录信息授权已核验。可手动读取目录信息。":"当前项目授权已核验。可手动读取文件列表。":"当前工作区没有项目授权。"};
  });
  function changeGrant(kind){
    if(mutationBlocked()||!grant&&kind==="revoke"||!current())return;
    const prior=snapshot,known=grant,expectedEpoch=visibilityEpoch,focus=nativeActionFocus(panel);
    return nativeOperation(async()=>{
      try{
        const before=await sameSnapshot(prior,expectedEpoch);
        // The native chooser is the only source of a root. No renderer path,
        // approval boolean or automatically repeated operation is accepted.
        const receipt=kind==="choose"?await bridge.chooseProjectRoot(before):await bridge.revokeProjectGrant(before,known);
        const next=await sameSnapshot(before,expectedEpoch),actual=await bridge.projectGrant(next);
        if(kind==="choose"&&receipt.status==="denied"){
          if(!equalGrant(known,actual))throw Error();
          message="未批准选择文件夹。原授权保持不变。";
        }else if(kind==="choose"){
          const {status,...expected}=receipt;if(!equalGrant(expected,actual))throw Error();
          message=metadataOnly(before)?"已核验目录信息授权。不会读取或发送文件内容。":ownedOnly(before)?"已核验已有私有项目只读授权。不会自动读取文件或发送内容。":"已核验只读授权。不会自动读取文件或发送内容。";
        }else{
          if(actual!==null)throw Error();
          message="已撤销当前工作区的文件夹授权。";
        }
        await sameSnapshot(next,expectedEpoch);
        clearFiles();grant=actual;unknown=false;stateKey=key(next);return next;
      }catch{
        clearFiles();grant=undefined;unknown=true;
        throw Error("project grant outcome unconfirmed");
      }
    },{mutation:true,label:kind==="choose"?(ownedOnly(prior)?"选择已有私有项目文件夹":"选择项目文件夹"):"撤销项目授权"}).finally(()=>focus.finish(refresh));
  }
  choose.onclick=()=>changeGrant("choose");revoke.onclick=()=>changeGrant("revoke");
  function readDirectory(path){
    if(blocked()||unknown||!grant||!allowedPath(path))return;
    const selected=grant;readback=null;
    return safeRead(async before=>{
      const result=await bridge.listProjectDirectory(before,selected,path);
      return ()=>{components=[...path];listing=result;readback=null;focusTarget={kind:"location"};message=metadataOnly(before)?"已读取当前目录信息。仅显示允许访问的条目。":"已读取当前文件列表。仅显示允许访问的条目。"};
    });
  }
  browse.onclick=()=>readDirectory(components);
  up.onclick=()=>{if(listing&&components.length)return readDirectory(components.slice(0,-1))};
  root.onclick=()=>{if(listing&&components.length)return readDirectory([])};
  function openEntry(entry){
    if(blocked()||unknown||!grant||!listing||!listing.entries.includes(entry))return;
    const path=[...components,entry.name];if(!allowedPath(path,false))return;
    if(entry.kind==="directory")return readDirectory(path);
    if(!["text","owned-area"].includes(projectAccessMode(snapshot))||entry.kind!=="file"||entry.bytes>1048576)return;
    const selected=grant;readback=null;
    return safeRead(async before=>{
      const result=await bridge.readProjectText(before,selected,path);
      return ()=>{readback={name:entry.name,bytes:result.bytes,text:result.text};focusTarget={kind:"preview"};message="已读取文本预览。内容不会自动加入对话或发送。"};
    });
  }
  // Observe removals of the open attribute, not merely the final toggle
  // event: an open→close→open in one turn may coalesce into a single event.
  // Every closure invalidates outstanding disclosure readbacks.
  const visibility=new MutationObserver(records=>{
    if(records.some(record=>record.oldValue!==null)){
      ++visibilityEpoch;clearFiles();rendered=null;update();
    }
  });
  visibility.observe(panel,{attributes:true,attributeFilter:["open"],attributeOldValue:true});
  // Opening updates the control gates but never reads the filesystem.
  panel.ontoggle=()=>update();
  $("project-close-preview").onclick=()=>{
    if(!readback)return;
    focusTarget={kind:"entry",name:readback.name};readback=null;rendered=null;update();
  };
  return {update};
}

/** Actual native provider configuration. Browser-local state/export never
 * receives endpoint or credential values. Password inputs are cleared before
 * the native invocation and no secret is read back or logged. */
function createProviderView(){
  const refresh=$("provider-refresh"),enable=$("provider-enable"),controls=$("provider-controls"),
    create=$("provider-create"),activate=$("provider-activate"),choice=$("provider-choice"),
    endpoint=$("provider-endpoint"),model=$("provider-model"),mode=$("provider-mode"),transport=$("provider-transport"),
    keyInput=$("provider-key"),activateKey=$("provider-activate-key"),disconnect=$("provider-disconnect"),openChat=$("provider-open-chat"),setupGuide=$("provider-c5-setup-guide");
  let message="",rendered,renderedLifecycle=false,renderedReactivation=false,lifecyclePending=null,lifecycleButtons=[];
  function providerOperation(work,options){
    const focus=nativeActionFocus($("provider-card"));
    return nativeOperation(work,options).finally(()=>focus.finish(refresh));
  }
  const priorBlockers=()=>snapshot?.capabilities?.modelRecovery===true&&!snapshot.capabilities.runtime&&snapshot.runs.some(r=>r.phase!=="closed");
  const localAvailable=()=>snapshot?.capabilities?.modelLocalTransport===true;
  const chosenTransport=()=>localAvailable()?transport.value:"public-https";
  const localChoice=()=>chosenTransport()==="local-loopback-anonymous";
  const transportLabel=p=>({"public-https":"HTTPS 服务","local-loopback-anonymous":"本机 HTTP（无需密钥）","unavailable":"连接方式不可用"}[p.transport]??"");
  const selectable=p=>p.state==="enabled"&&p.transport!=="unavailable"&&(!c5Reactivation()||p.projectReactivationEligible===true);
  const selected=()=>providers?.profiles.find(p=>p.id===choice.value&&selectable(p));
  // The native phase guard is global, not just the currently rendered model.
  // Queued local plans are not executing and do not prevent profile changes.
  const durableBusy=()=>snapshot?.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase))===true;
  const sessionUncertain=()=>providers?.sessionUncertain===true;
  const confirmed=()=>snapshot?.capabilities?.modelSetup===true&&!!providers&&
    providers.runtimeEnabled===snapshot.capabilities.runtime&&
    ((snapshot.capabilities.modelDisconnect===true)===(typeof providers.sessionUncertain==="boolean"));
  const lifecycleAvailable=()=>confirmed()&&!c5ProfileBlocked()&&snapshot.capabilities.modelProfileLifecycle===true;
  const commonLocked=()=>waveConflict()||bridgeBusy||bridgeUncertain||!!lifecyclePending||!confirmed()||!providers.runtimeEnabled||sessionUncertain()||durableBusy()||!!transcriptView?.hasActiveModel();
  const locked=()=>commonLocked()||c5ProfileBlocked();
  const activationLocked=()=>commonLocked()||c5ProviderReadBlocked();
  // Supported teamExecutionSetup is not proof the volatile current team
  // and execution setup was actually enabled this session.
  const c5RuntimeSetup=()=>typeof teamCatalogView!=="undefined"?teamCatalogView?.c5RuntimeSetup():null;
  const c5NeedsSetup=()=>c5Mode()&&snapshot?.capabilities?.runtime!==true&&!c5RuntimeSetup();
  const listingPanel=$("model-listing"),listingUrl=$("listing-url"),listingKey=$("listing-key"),
    listingStatus=$("listing-status"),listingResults=$("listing-results"),listingRequest=$("listing-request");
  let listingGeneration=0,listingOwner=null;
  function resetListing(clearUrl=true){
    listingGeneration++;
    listingKey.value="";
    if(clearUrl)listingUrl.value="";
    listingStatus.textContent="";
    listingResults.replaceChildren();
    listingResults.hidden=true;
  }
  function updateListing(){
    const visible=snapshot?.capabilities?.modelListing===true && confirmed() && providers.runtimeEnabled &&
      !sessionUncertain() && !bridgeUncertain;
    if(!visible||listingOwner!==providers)resetListing();
    listingOwner=providers;
    listingPanel.hidden=!visible;
    listingKey.hidden=$("listing-key-label").hidden=localChoice();
    if(localChoice())listingKey.value="";
    for(const field of [listingUrl,listingKey,listingResults,listingRequest])
      field.disabled=!visible||locked()||(field===listingKey&&localChoice());
  }
  listingUrl.oninput=()=>resetListing(false);
  listingPanel.ontoggle=()=>{if(!listingPanel.open)resetListing()};
  listingResults.onchange=()=>{
    if(locked()||listingResults.hidden||!listingResults.value)return;
    model.value=listingResults.value;
    model.focus();
  };
  $("listing-form").onsubmit=event=>{
    event.preventDefault();
    if(locked()||listingPanel.hidden||!listingPanel.open||listingRequest.disabled)return;
    const url=endpoint.value,listUrl=listingUrl.value,kind=chosenTransport(),before=snapshot,known=providers;
    let secret=localChoice()?null:listingKey.value||null;
    resetListing(false);
    const generation=listingGeneration;
    if(!url.endsWith("/chat/completions")||listUrl!==url.slice(0,-"/chat/completions".length)+"/models"||
       providerInputIssue(url,"listing",secret===null?"anonymous":"bearer-required",secret,kind)){
      listingStatus.textContent="请核对两个接口地址和查询密钥。地址应仅在末尾的 /chat/completions 和 /models 处不同。";
      return;
    }
    listingStatus.textContent="等待原生确认和查询结果…";
    return nativeOperation(async()=>{
      try{
        const pending=bridge.listProviderModels(before,known,url,listUrl,kind,secret);
        secret=null;
        const result=await pending;
        if(generation!==listingGeneration||!listingPanel.open||endpoint.value!==url||listingUrl.value!==listUrl||
           chosenTransport()!==kind||providers!==known)return before;
        if(result.status==="denied")listingStatus.textContent="未批准查询。";
        else if(!result.models.length)listingStatus.textContent="没有可用的模型 ID，请手动填写。";
        else{
          const empty=el("option","选择模型 ID");empty.value="";listingResults.append(empty);
          for(const id of result.models){
            const option=el("option",id);option.value=id;listingResults.append(option);
          }
          listingResults.hidden=false;
          listingStatus.textContent="已读取 "+result.models.length+" 个模型。选择后仍需确认创建配置。";
        }
      }catch{
        if(generation===listingGeneration)listingStatus.textContent="查询失败，请检查服务地址和认证信息，或手动填写模型 ID。";
      }
      return before;
    });
  };
  function keys(){
    const disabled=locked(),profile=selected();
    const local=localChoice();
    if(local)mode.value="anonymous";
    mode.disabled=disabled||local;
    $("provider-mode-label").hidden=mode.hidden=local;
    $("provider-key-label").hidden=keyInput.hidden=local;
    keyInput.disabled=disabled||local||mode.value==="anonymous";
    keyInput.required=!local&&mode.value==="bearer-required";
    if(mode.value==="anonymous"||!confirmed()||!providers.runtimeEnabled||sessionUncertain())keyInput.value="";
    const localProfile=profile?.transport==="local-loopback-anonymous";
    $("provider-activate-key-label").hidden=activateKey.hidden=localProfile;
    activateKey.disabled=activationLocked()||!profile||profile.mode==="anonymous";
    activateKey.required=profile?.mode==="bearer-required";
    if(!profile||profile.mode==="anonymous"||!confirmed()||!providers.runtimeEnabled||sessionUncertain())activateKey.value="";
  }
  function update(){
    refresh.disabled=!bridge||bridgeBusy||waveConflict()||c5ProviderReadBlocked()||!!transcriptView?.hasActiveModel();
    const selectedWorkspace=snapshot?.workspaces.some(w=>w.id===snapshot.selectedWorkspaceId);
    const workspaceNavigation=snapshot?.capabilities?.workspaces===true;
    openChat.hidden=snapshot?.capabilities?.transcript!==true||(!selectedWorkspace&&!workspaceNavigation);
    openChat.disabled=bridgeBusy||openChat.hidden;
    openChat.textContent=selectedWorkspace?"返回当前工作区对话":
      snapshot?.workspaces.length?"选择原生工作区":"创建原生工作区";
    const guide=$("provider-guide");
    guide.hidden=!confirmed()||bridgeBusy||bridgeUncertain||!!lifecyclePending||
      sessionUncertain()||priorBlockers()||durableBusy()||!!transcriptView?.hasActiveModel();
    if(guide.hidden)guide.textContent="";
    else if(!providers.runtimeEnabled)guide.textContent="第 1 步 · 启用模型服务。请先阅读并确认桌面端提示。";
    else if(!activeModelProfile(providers)){
      guide.textContent=providers.profiles.some(selectable)?
        "第 2 步 · 选择已有配置并启用。重启后需重新输入所需的 API Key。":
        "第 2 步 · 创建模型配置。请核对接口地址和模型 ID，再按需输入 API Key。";
    }else if(!selectedWorkspace){
      guide.textContent=workspaceNavigation?
        "第 3 步 · "+(snapshot.workspaces.length?"选择":"创建")+"工作区，以保存对话记录。":
        "当前没有已选工作区，暂时无法发送模型消息。";
    }else{
      guide.textContent="第 3 步 · 返回工作区对话，输入消息并选择「发送给模型」。仅保存记录不会发出请求。";
    }
    enable.hidden=!confirmed()||providers.runtimeEnabled;
    enable.disabled=c5NeedsSetup()||waveConflict()||c5ProviderReadBlocked()||bridgeBusy||bridgeUncertain||!!lifecyclePending||!confirmed()||sessionUncertain()||priorBlockers()||!!transcriptView?.hasActiveModel();
    controls.hidden=!confirmed()||!providers.runtimeEnabled;
    setupGuide.hidden=!c5NeedsSetup();setupGuide.disabled=setupGuide.hidden||bridgeBusy;
    create.hidden=c5ProfileBlocked();
    $("provider-transport-field").hidden=!localAvailable();
    transport.disabled=locked()||!localAvailable();
    if(!localAvailable())transport.value="public-https";
    $("provider-endpoint-label").textContent=localChoice()?"完整本机 HTTP Chat Completions 地址（固定回环地址、端口和路径）":"完整 HTTPS Chat Completions 地址（不含 API Key，不自动追加路径）";
    endpoint.placeholder=localChoice()?"http://127.0.0.1:11434/v1/chat/completions":"https://api.example.com/v1/chat/completions";
    $("provider-local-hint").hidden=!localChoice();
    $("provider-status").textContent=c5Reactivation()?(bridgeBusy?"等待原生服务…":sessionUncertain()||bridgeUncertain?"既有配置重新启用结果未确认；请读取核对，不会自动重连。":providers===null?"既有配置及资格未核验；请读取实际配置，不会自动重连。":message||"专用项目任务模式仅可重新启用原生核验的既有绑定配置。需明确原生确认并另行更新同一席位、同一模型的绑定；不会自动重连或启动任务。"):c5ProfileBlocked()?"专用项目任务模式当前禁止普通模型配置操作。请读取项目任务状态核对；不会自动重连。":waveConflict()?"团队批次尚未确认结束；仅显示上次已核验的模型配置，暂不读取或更改。":bridgeBusy?"等待原生服务…":sessionUncertain()?"原生模型会话状态不确定。请重启应用并核对记录，不会自动重连或重试。":bridgeUncertain?"上一操作结果未确认。请读取配置核对，不要重复创建。":(!bridge?"请在 Pixh 桌面端配置模型与请求规则。":providers===undefined?"尚未读取模型配置。":providers===null?"当前原生模型配置不可用，请读取核对。":!confirmed()?"模型配置与当前原生状态尚未核验，请读取配置。":durableBusy()?"仍有运行中或结果未确认的原生任务，结束后才能更改模型连接。":message|| (providers.runtimeEnabled?(activeModelProfile(providers)?"原生模型配置已启用。发送前仍需原生确认。":"模型服务已启用，请创建或启用配置。"):priorBlockers()?"仍有未结束的原生任务，请在所属工作区核对后再启用模型服务。":"启用需要原生确认；不会自动发送模型请求。"));
    if(c5NeedsSetup()&&!bridgeBusy&&!bridgeUncertain&&!sessionUncertain())$("provider-status").textContent="请先读取并确认当前原生团队目录和执行配置已启用，再启用项目模式的模型服务。不会自动启用。";
    if(!c5Mode()&&confirmed()&&!providers.runtimeEnabled&&!bridgeBusy&&!bridgeUncertain&&!sessionUncertain()&&
      snapshot.capabilities.teamSetup===true&&(snapshot.capabilities.teamCatalog!==true||snapshot.capabilities.teamExecutionSetup===true))
      $("provider-status").textContent+=snapshot.capabilities.teamExecutionSetup===true?" 如需配置智能体，请依次启用团队目录、执行配置，再启用模型服务。":" 如需同时使用团队，请先在团队任务中启用原生团队目录。";
    if(lifecyclePending&&!bridgeBusy&&!sessionUncertain())$("provider-status").textContent="模型配置状态变更尚未核验。请读取配置；不会自动重试。若无法核验，请重启后检查已有配置。";
    const lifecycle=lifecycleAvailable();
    const reactivation=c5Reactivation();
    if(rendered!==providers||renderedLifecycle!==lifecycle||renderedReactivation!==reactivation){
      lifecycleButtons=[];
      const previous=choice.value;
      const list=$("provider-list");list.replaceChildren();choice.replaceChildren();
      const empty=el("option","请选择模型配置");empty.value="";choice.append(empty);
      for(const p of providers?.profiles??[]){
        if(p.state==="removed")continue;
        const active=p.id===providers.activeProfileId&&p.revision===providers.activeProfileRevision;
        const row=el("li",undefined,"provider-profile-row");
        row.append(el("span",p.model+" · #"+p.id+" / v"+p.revision+" · "+(active?"当前配置":reactivation?(p.projectReactivationEligible===true?"已核验可重新启用":"不可重新启用"):p.state==="enabled"?(p.transport==="unavailable"?"不可连接":"可启用"):"已停用")+(transportLabel(p)?" · "+transportLabel(p):"")+(p.transport==="local-loopback-anonymous"?"":" · "+({anonymous:"无需密钥",ready:"已提供密钥",missing:"未提供密钥"}[p.credentialStatus]))));
        if(lifecycle){
          const actions=el("div",undefined,"provider-profile-actions");
          for(const [state,label] of [[p.state==="enabled"?"disabled":"enabled",p.state==="enabled"?"停用":"恢复可用"],["removed","移除"]]){
            if(state==="enabled"&&p.transport==="unavailable")continue;
            const button=el("button",label+"配置");button.type="button";button.id="provider-state-"+state+"-"+p.id;
            button.setAttribute("aria-label",label+"配置 "+p.model+" · #"+p.id);
            button.onclick=()=>changeProfileState(p,state);lifecycleButtons.push(button);actions.append(button);
          }
          row.append(actions);
        }
        list.append(row);
        if(selectable(p)){const o=el("option",p.model+" · #"+p.id+(transportLabel(p)?" · "+transportLabel(p):""));o.value=p.id;choice.append(o)}
      }
      choice.value=providers?.profiles.some(p=>p.id===previous&&selectable(p))?previous:providers?.activeProfileId??"";
      rendered=providers;renderedLifecycle=lifecycle;renderedReactivation=reactivation;
    }
    for(const button of lifecycleButtons)button.disabled=locked()||!lifecycle;
    for(const field of [endpoint,model,mode,$("provider-create-submit")])field.disabled=locked();
    choice.disabled=activationLocked();
    $("provider-activate-submit").disabled=activationLocked()||!selected();
    $("provider-activate-submit").textContent=reactivation?"原生确认并重新启用既有配置":"确认并启用";
    disconnect.hidden=!confirmed()||c5ProfileBlocked()||snapshot.capabilities.modelDisconnect!==true||!activeModelProfile(providers);
    disconnect.disabled=locked()||disconnect.hidden;
    $("provider-disconnect-hint").hidden=disconnect.hidden;
    keys();
    updateListing();
  }
  async function refreshStatus(){
    if(!bridge||bridgeBusy||waveConflict()||c5ProviderReadBlocked()||transcriptView?.hasActiveModel())return;
    message="";
    return providerOperation(async()=>{
      const next=await bridge.snapshot(),actual=await readProviders(next);
      if(lifecyclePending&&next.capabilities.modelProfileLifecycle===true&&actual&&matchesLifecycleReadback(actual,lifecyclePending.known,lifecyclePending.profile,lifecyclePending.state)){
        lifecyclePending=null;message="已核验配置状态变更。模型连接未启用；不会自动连接。";
      }
      return next;
    });
  }
  function matchesProviderReadback(actual,known,disconnected=false){
    const rows=new Map(actual.profiles.map(p=>[p.id,p]));
    return actual.runtimeEnabled===known.runtimeEnabled&&actual.transcriptBody===known.transcriptBody&&
      actual.sessionUncertain===known.sessionUncertain&&actual.sessionUncertain!==true&&
      actual.catalogRevision===known.catalogRevision&&actual.activeProfileId===(disconnected?null:known.activeProfileId)&&
      actual.activeProfileRevision===(disconnected?null:known.activeProfileRevision)&&rows.size===known.profiles.length&&
      known.profiles.every(p=>{const row=rows.get(p.id);return !!row&&Object.keys(p).every(k=>
        row[k]===(disconnected&&p.id===known.activeProfileId&&k==="credentialStatus"?"missing":p[k]))});
  }
  function matchesLifecycleReadback(actual,known,profile,state){
    const rows=new Map(actual.profiles.map(p=>[p.id,p]));
    return actual.runtimeEnabled===known.runtimeEnabled&&actual.transcriptBody===known.transcriptBody&&actual.sessionUncertain===false&&
      actual.catalogRevision===known.catalogRevision+1&&actual.activeProfileId===null&&actual.activeProfileRevision===null&&rows.size===known.profiles.length&&
      known.profiles.every(p=>{const row=rows.get(p.id);return !!row&&Object.keys(p).every(k=>row[k]===(k==="credentialStatus"?"missing":
        p.id===profile.id&&k==="state"?state:p.id===profile.id&&k==="revision"?p.revision+1:p.id===profile.id&&k==="transport"&&state==="removed"?"unavailable":p[k]))});
  }
  function changeProfileState(profile,state){
    if(locked()||!lifecycleAvailable()||!providers.profiles.some(p=>p.id===profile.id&&p.revision===profile.revision&&p.state===profile.state))return;
    const before=snapshot,known=providers;
    lifecyclePending={known,profile,state};message="";keyInput.value="";activateKey.value="";
    return providerOperation(async()=>{
      providers=null;
      const receipt=await bridge.setProviderProfileState(before,known,profile.id,profile.revision,state);
      const next=await bridge.snapshot(),actual=await readProviders(next);
      if(next.capabilities.modelProfileLifecycle!==true||!actual||
        !(receipt.status==="denied"?matchesProviderReadback(actual,known):matchesLifecycleReadback(actual,known,profile,state))){
        providers=null;throw Error("provider state readback mismatch");
      }
      lifecyclePending=null;
      message=receipt.status==="denied"?"未批准更改配置状态。":state==="removed"?"配置已移除，不可恢复。模型连接已断开。":
        state==="disabled"?"配置已停用。模型连接已断开。":"配置已恢复可用；模型连接未启用，请明确启用配置。";
      return next;
    },{mutation:true,label:"更改模型配置状态"});
  }
  async function verifyActivation(receipt,known,expected){
    const next=await bridge.snapshot(),actual=await readProviders(next);
    if(!actual)throw Error("provider readback unavailable");
    if(receipt.status==="denied"){
      // A declined native dialog must leave the actual catalog and selection
      // unchanged. Never present an ambiguous mutation as a confirmed denial.
      if(!matchesProviderReadback(actual,known)){providers=null;throw Error("provider denial readback mismatch")}
      message="未批准模型配置，未发送请求。";return next;
    }
    const active=activeModelProfile(actual);
    if(!active||actual.catalogRevision!==receipt.catalogRevision||active.id!==receipt.profileId||active.revision!==receipt.profileRevision||(expected&&(active.transport!==expected.transport||active.model!==expected.model||active.mode!==expected.mode))){providers=null;throw Error("provider receipt mismatch")}
    if(c5Reactivation(next)){
      const prior=known.profiles.find(p=>p.id===active.id),rows=new Map(actual.profiles.map(p=>[p.id,p]));
      if(!prior||prior.projectReactivationEligible!==true||actual.profiles.length!==known.profiles.length||
        !known.profiles.every(p=>{const row=rows.get(p.id);return !!row&&Object.keys(p).every(k=>k==="credentialStatus"||
          row[k]===(p.id===prior.id&&k==="revision"?receipt.profileRevision:p[k]))})){
        providers=null;throw Error("same route reactivation readback mismatch");
      }
      message="同一既有配置已重新启用并核验。请在团队配置中明确更新同一席位的模型绑定；未自动发送任务。";
    }else message="模型配置已启用，发送前仍需原生确认。";return next;
  }
  refresh.onclick=refreshStatus;
  openChat.onclick=()=>{
    if(openChat.hidden||openChat.disabled||bridgeBusy||snapshot?.capabilities?.transcript!==true)return;
    if(snapshot.workspaces.some(w=>w.id===snapshot.selectedWorkspaceId)){
      show("native-chat");
      return transcriptView?.refresh();
    }
    // A newly configured desktop may still have no workspace. This is
    // navigation only: do not implicitly create or select any workspace.
    if(snapshot.capabilities.workspaces!==true)return;
    show("team");
    const field=$(snapshot.workspaces.length?"native-workspace-choice":"native-workspace-title");
    if(field&&!field.disabled)field.focus();
  };
  setupGuide.onclick=()=>{
    if(setupGuide.disabled||!c5NeedsSetup())return;
    show("team");const target=$(snapshot?.capabilities?.teamCatalog===true?"team-execution-refresh":"team-setup-refresh");
    if(target&&!target.disabled&&target.getClientRects().length)target.focus();
  };
  enable.onclick=()=>{
    if(enable.disabled||c5NeedsSetup()||waveConflict()||c5ProviderReadBlocked()||!confirmed()||providers.runtimeEnabled||bridgeBusy||bridgeUncertain||lifecyclePending||sessionUncertain()||priorBlockers()||transcriptView?.hasActiveModel())return;
    const before=snapshot,priorBody=providers.transcriptBody,actualTeamSetup=c5Mode()?c5RuntimeSetup():undefined;message="";
    return providerOperation(async()=>{
      providers=null;
      const result=await bridge.enableModelRuntime(before,actualTeamSetup);
      const next=await bridge.snapshot(),actual=await readProviders(next);
      if(!actual||actual.sessionUncertain===true||actual.transcriptBody!==result.transcriptBody||next.revision<result.revision||
        (result.status==="enabled"&&(!actual.runtimeEnabled||!next.capabilities.runtime))||
        (result.status==="denied"&&(actual.runtimeEnabled||next.capabilities.runtime||result.transcriptBody!==priorBody))){providers=null;throw Error("runtime enable readback mismatch")}
      message=result.status==="enabled"?"原生模型服务已启用。":"未批准启用模型服务。";return next;
    },{mutation:true,label:"启用模型服务"});
  };
  transport.onchange=()=>{
    // No automatic inference or reuse of an address/key across transport modes.
    resetListing();endpoint.value="";keyInput.value="";mode.value=localChoice()?"anonymous":"bearer-required";
    message="";update();
  };
  // A manually edited destination must never inherit a credential typed
  // for the previous destination. Native confirmation is still required.
  // The separate activation form keeps its own selected-profile draft.
  endpoint.oninput=()=>{
    resetListing();
    if(!keyInput.value)return;
    keyInput.value="";
    message="服务地址已变更，已清除创建配置的 API Key。请核对地址后重新输入。";
    update();
  };
  mode.onchange=keys;
  choice.onchange=()=>{activateKey.value="";update()};
  function reportIssue(issue,password){
    const [field,hint]={
      endpoint:[endpoint,localChoice()?"请输入完整本机 HTTP 地址：127.0.0.1 或 [::1]，非默认显式端口及接口路径。不使用 localhost、密钥、查询参数和片段。":"请输入完整的 HTTPS 地址，使用小写域名并包含接口路径，去掉账号、密码、查询参数和片段。"],
      transport:[transport,"请选择有效的模型服务连接方式。"],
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
    const known=providers,before=snapshot,url=endpoint.value,modelId=model.value,auth=localChoice()?"anonymous":mode.value,kind=chosenTransport();
    let credential=auth==="anonymous"?null:keyInput.value;
    keyInput.value="";message="";
    const issue=providerInputIssue(url,modelId,auth,credential,kind);
    if(issue)return reportIssue(issue,keyInput);
    return providerOperation(async()=>{
      // Invoke once; clear the transient string reference before awaiting.
      providers=null;
      const pending=bridge.createProviderProfile(known,url,modelId,auth,credential,...(before.capabilities.modelLocalTransport===true?[kind,before]:[undefined,before]));
      credential=null;
      const receipt=await pending;
      const next=await verifyActivation(receipt,known,before.capabilities.modelLocalTransport===true?{transport:kind,model:modelId,mode:auth}:null);
      if(receipt.status==="activated"){endpoint.value="";model.value=""}
      return next;
    },{mutation:true,label:"创建模型配置"});
  };
  activate.onsubmit=e=>{
    e.preventDefault();const profile=selected();if(activationLocked()||!profile)return;
    const known=providers,before=snapshot;let credential=profile.mode==="anonymous"?null:activateKey.value;
    activateKey.value="";message="";
    const issue=providerCredentialIssue(profile.mode,credential);
    if(issue)return reportIssue(issue,activateKey);
    return providerOperation(async()=>{
      providers=null;
      const pending=bridge.activateProviderProfile(known,profile.id,profile.revision,credential,before);
      credential=null;
      return verifyActivation(await pending,known,before.capabilities.modelLocalTransport===true?profile:null);
    },{mutation:true,label:"启用模型配置"});
  };
  disconnect.onclick=()=>{
    if(locked()||disconnect.hidden||disconnect.disabled||!activeModelProfile(providers))return;
    const before=snapshot,known=providers;message="";
    keyInput.value="";activateKey.value="";
    return providerOperation(async()=>{
      providers=null;
      const receipt=await bridge.disconnectProvider(before,known);
      const next=await bridge.snapshot(),actual=await readProviders(next);
      if(next.capabilities.modelDisconnect!==true||!actual||
        !matchesProviderReadback(actual,known,receipt.status==="disconnected")){
        providers=null;throw Error("provider disconnect readback mismatch");
      }
      message=receipt.status==="disconnected"?"当前模型连接已断开。会话密钥已清除，配置仍保留。":"未批准断开模型连接。";
      return next;
    },{mutation:true,label:"断开模型连接"});
  };
  function discardDraftCredentials(){
    resetListing();
    keyInput.value = activateKey.value = "";
  }
  return {update,refresh:refreshStatus,discardDraftCredentials};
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
      if(version!==previewVersion||view!=="settings"||!available()||bridgeUncertain)return;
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
    if(view!=="settings"||!available()||bridgeUncertain)clearSample();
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
  const panel=$("native-chat"),input=$("transcript-input"),refresh=$("transcript-refresh"),more=$("transcript-more"),latestButton=$("transcript-latest"),save=$("transcript-save"),reconcile=$("transcript-reconcile"),
    send=$("model-send"),sendSaved=$("model-send-saved"),savedHint=$("model-saved-hint"),cancelModel=$("model-cancel"),checkModelButton=$("model-check"),
    openModelSettings=$("model-open-settings"),openWorkspaces=$("model-open-workspaces");
  const states=new Map();let shownKey=null,loaded=null,rendered=null,focusIntent=null,modelTimer=null,renderedRecovery=null;
  let entryReadPending=false,entryReadScheduled=false;
  // Actual owned runtime cannot exist without body storage. This fallback
  // permits durable reply readback when profile metadata is busy/unavailable,
  // but never grants a profile or send permission.
  const body=(s=snapshot)=>c5Mode(s)||providers?.transcriptBody===true||(s?.capabilities?.modelSetup===true&&s.capabilities.runtime===true);
  const waiting=m=>!!m&&["requesting","admitted","unknown","verifying"].includes(m.state);
  const keyOf=scope=>scope?scope.id+":"+scope.workspaceEpoch:null;
  const currentScope=()=>transcriptScope(snapshot);
  const draft=key=>{if(!states.has(key))states.set(key,{text:"",pending:null,model:null,recoveryUnknown:false,recovery:null,recoveryPending:null,recoveryMessage:"",recoveryPage:0,savedSendMessage:"",savedSendBlocked:false});return states.get(key)};
  const currentLoaded=()=>loaded&&loaded.key===shownKey&&loaded.revision===snapshot?.revision;
  const latestLoaded=rows=>!!rows&&(rows.window===true?rows.latest===true:rows.next===null);
  function savedUser(box,rows){
    const row=rows?.entries.at(-1);
    if(!latestLoaded(rows)||row?.role!=="user"||row.replyTo!==null||box?.pending||box?.text||box?.savedSendBlocked||
      (box?.model&&!(box.model.state==="denied"&&box.model.runId===null&&box.model.userMessageId===row.id)))return null;
    if(rows.window===true&&(rows.tail?.id!==row.id||rows.tail.revision!==row.revision))return null;
    return row;
  }
  const sameUser=(a,b)=>!!a&&!!b&&a.id===b.id&&a.revision===b.revision&&a.role===b.role&&a.replyTo===b.replyTo&&a.text===b.text;
  const windowEnabled=s=>s?.capabilities?.transcriptWindow===true;
  const recoveryEnabled=s=>!c5Mode(s)&&s?.capabilities?.modelRecovery===true&&!s.capabilities.runtime;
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
      if(found){
        box.pending=null;box.text="";
        // A positively read-back new user record is not the previous model
        // request. Retire only its terminal presentation, never an admitted,
        // uncertain or verifying run, and never alter historical rows.
        if(!waiting(box.model))box.model=null;
        box.savedSendMessage="";box.savedSendBlocked=false;
      }
    }
    loaded={key,revision:s.revision,entries,next:page.nextAfterRevision};
  }
  function acceptWindow(s,scope,before,page){
    // History browsing never establishes the current tail or clears a
    // possibly admitted draft; use latest only for append/model readback.
    if(before===null)acceptPage(s,scope,[],{entries:page.entries,nextAfterRevision:null});
    else loaded={key:keyOf(scope),revision:s.revision,entries:page.entries,next:null};
    loaded={...loaded,window:true,latest:before===null,older:page.previousBeforeRevision,tail:page.tail};
  }
  async function loadLatest(s,scope){
    if(windowEnabled(s)){
      const page=await bridge.readTranscriptWindow(s,null,100,body(s));
      acceptWindow(s,scope,null,page);
    }else{
      const page=await bridge.readTranscript(s,0,100,[],body(s));
      acceptPage(s,scope,[],page);
    }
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
    const fresh=currentLoaded(),tail=fresh&&latestLoaded(loaded);
    let status;
    if(!bridge)status="未连接原生服务。本地记录仍可独立使用。";
    else if(bridgeBusy)status="等待原生服务…";
    else if(!snapshot)status="原生状态未确认，请读取原生记录。";
    else if(snapshot.capabilities.transcript!==true)status="当前服务未开放原生记录能力。";
    else if(!scope)status=snapshot.capabilities.workspaces===true?
      "尚未选择原生工作区，请创建或选择工作区后继续。":"未选择原生工作区，当前服务不提供工作区管理。";
    else if(box.pending)status=box.pending.receipt?"原生提交回执已取得，记录尚待核验。仅可读取，不会重发。":"保存结果未确认。请读取原生记录并人工核对，不会重发。";
    else if(!fresh)status="原生记录尚未读取或版本已变更，请读取当前记录。";
    else if(!tail)status=loaded.window===true?"正在查看较早记录；返回最新记录后可继续对话，草稿保留。":"仍有后续记录，请加载到末尾后保存。";
    else status=loaded.entries.length?
      (snapshot.capabilities.modelSetup===true&&body()?"原生记录已核验。发送模型需原生确认。":"原生记录已核验。不会调用模型。"):
      "此工作区尚无原生记录。";
    $("transcript-status").textContent=status;
    const modelState=box?.model,metadataConfirmed=snapshot?.capabilities?.modelSetup===true&&providers?.runtimeEnabled===snapshot.capabilities.runtime&&
      ((snapshot.capabilities.modelDisconnect===true)===(typeof providers?.sessionUncertain==="boolean")),
      profile=metadataConfirmed&&snapshot.capabilities.runtime===true?activeModelProfile(providers):null;
    const durableBusy=snapshot?.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase))===true;
    const canEdit=!!scope&&!!tail&&!c5Mode()&&!waveConflict()&&!bridgeBusy&&!bridgeUncertain&&!box.pending&&!recoveryBlocked(snapshot,box)&&!waiting(modelState)&&
      !(snapshot?.capabilities?.modelSetup===true&&snapshot.capabilities.runtime===true&&!metadataConfirmed);
    input.disabled=!canEdit;
    if(input.value!==(box?.text??""))input.value=box?.text??"";
    $("transcript-count").textContent=transcriptTextBytes(input.value)+" / "+(body()?65536:2000)+" UTF-8 字节 · Ctrl / ⌘ + Enter "+(profile?(durableBusy?"暂不可发送":"发送"):"保存");
    try{transcriptText(input.value,body());save.disabled=!canEdit}catch{save.disabled=true}
    send.hidden=c5Mode()||!profile||!snapshot?.capabilities.runtime;
    send.disabled=save.disabled||send.hidden||durableBusy;
    const saved=canEdit&&profile&&!snapshot.runs.some(r=>r.phase!=="closed")?savedUser(box,loaded):null;
    sendSaved.hidden=!saved;sendSaved.disabled=!saved;
    sendSaved.textContent=saved?"发送已保存消息 #"+saved.id+"（原生确认）":"发送已保存消息";
    savedHint.hidden=!box?.savedSendMessage&&!saved;
    savedHint.textContent=box?.savedSendMessage||(saved?"只发送当前已保存的最新用户消息，不重复保存；仍需核验未绑定运行并进行原生确认。":"");
    const text=modelState?({requesting:"等待原生发送确认…",admitted:!snapshot?.capabilities.runtime?"发现未结算的模型任务；当前模型服务未启用，远端结果不确定。仅可核对，不会重发。":modelState.cancelRequested?"已请求取消，正在核对。远端结果尚不确定。":"已提交模型，等待真实回复…",unknown:"模型操作结果尚未确认。请核对状态，不要重复发送。",verifying:"模型已结束，正在核验原生回复…",completed:"已核验原生模型回复。",denied:"消息已保存；未批准发送。","not-attempted":"消息已保存；模型请求未尝试。","remote-outcome-unknown":"本地模型任务已结束；远端结果不确定。未生成虚构回复。"}[modelState.state]??""):
      box?.recoveryUnknown?"历史模型状态尚未核验，请重新读取原生记录。不会重发。":
      providers?.sessionUncertain===true?"原生模型会话状态不确定。请重启应用并核对记录；不会重新发送。":
      c5Mode()?"当前为专用项目任务模式；原生对话仅供读取，不保存或发送普通模型消息。":waveConflict()?"团队批次尚未确认结束；暂不能保存或发送原生对话。":durableBusy?"仍有运行中或结果未确认的原生任务，暂不能发送模型消息。":profile?"当前模型："+profile.model+" · 发送前需要原生确认。":
      snapshot?.capabilities?.modelSetup===true&&snapshot.capabilities.runtime===true&&!metadataConfirmed?
        "模型配置尚未核验，请读取原生记录或模型配置。不会发送请求。":null;
    $("model-status").textContent=text??"未启用模型，仅保存记录。";
    // Tentative text only from the exact current active native run. Never
    // append, quote, copy into context, or reuse it as a transcript row.
    const provisional=modelState?.status;
    const fragment=active&&scope&&snapshot?.capabilities.runtime===true&&!bridgeUncertain&&
      modelState?.state==="admitted"&&!modelState.cancelRequested&&!modelState.cancelUnknown&&
      provisional?.phase==="dispatch-uncertain"&&provisional.cancelRequested===false&&
      provisional.revision===snapshot.revision&&provisional.workspaceId===scope.id&&
      provisional.workspaceEpoch===scope.workspaceEpoch ? provisional.preview : "";
    const live=$("live-text");
    $("live-reply").hidden=!fragment;
    if(live.textContent!==(fragment||"")){
      const follow=live.scrollHeight-live.scrollTop-live.clientHeight<32;
      live.textContent=fragment||"";
      if(follow)live.scrollTop=live.scrollHeight;
    }
    const recoveryNavigation=renderRecovery(snapshot,scope,box);
    const context=$("transcript-model-context"),selection=$("transcript-model-selection");
    context.hidden=snapshot?.capabilities?.modelSetup!==true;
    const modelLabel=context.hidden?"":providers?.sessionUncertain===true?"模型连接状态不确定 · 暂不可发送":
      !metadataConfirmed?"模型配置尚未核验":!snapshot.capabilities.runtime?"模型服务未启用 · 仅保存记录":
      profile?"当前模型："+profile.model+" · #"+profile.id+" / v"+profile.revision:
      "当前无已连接模型 · 仅保存记录";
    if(selection.textContent!==modelLabel)selection.textContent=modelLabel;
    // Only the idle, verified save-only state is already shown by the selector.
    $("model-status").hidden=metadataConfirmed&&!profile&&text===null;
    // This identity describes the read-back current profile, not the last
    // request's terminal result. Native confirmation still fences every send.
    openModelSettings.hidden=context.hidden;
    openModelSettings.disabled=bridgeBusy||[...states.values()].some(box=>waiting(box.model));
    const savedModel=metadataConfirmed&&providers.profiles.some(p=>p.state==="enabled"&&p.transport!=="unavailable");
    openModelSettings.textContent=profile?"切换 / 管理模型":
      !metadataConfirmed||providers?.sessionUncertain===true?"读取 / 配置模型":
      !snapshot.capabilities.runtime?"启用模型服务":savedModel?"启用已有模型":"连接模型";
    openWorkspaces.hidden=snapshot?.capabilities?.modelSetup!==true||
      (scope?!recoveryNavigation:snapshot?.capabilities.workspaces!==true);
    openWorkspaces.disabled=bridgeBusy;
    openWorkspaces.textContent=scope?"查看未结束任务 / 选择工作区":
      snapshot?.workspaces.length?"选择工作区":"创建工作区";
    checkModelButton.hidden=!waiting(modelState)||modelState?.state==="requesting";
    checkModelButton.disabled=bridgeBusy||!scope;
    cancelModel.hidden=!(snapshot?.capabilities.runtime===true&&modelState?.status?.phase==="dispatch-uncertain"&&!modelState.status.cancelRequested&&!modelState.cancelRequested&&!modelState.cancelUnknown&&modelState.status.revision===snapshot?.revision);
    cancelModel.disabled=bridgeBusy||bridgeUncertain||cancelModel.hidden;
    refresh.disabled=!bridge||bridgeBusy;
    const windowed=loaded?.window===true;
    more.textContent=windowed?"查看更早记录":"加载后续记录";
    more.hidden=!fresh||(windowed?loaded.older===null:loaded.next===null);
    more.disabled=bridgeBusy||(windowed?(!!box?.pending||waiting(modelState)):loaded?.entries.length>=10000);
    latestButton.hidden=!fresh||!windowed||loaded.latest===true;
    latestButton.disabled=bridgeBusy;
    reconcile.hidden=!(box?.pending&&tail&&!bridgeBusy);
    // A deliberate reset discards the unknown draft, never resends it.
    if(rendered!==loaded){
      const entries=$("transcript-entries");
      const atEnd = entries.scrollHeight - entries.scrollTop - entries.clientHeight < 32;
      const follow = active && atEnd && rendered?.next === null && loaded?.entries.length > rendered.entries.length;
      entries.replaceChildren();
      for(const e of loaded?.entries??[]){
        const item=el("article",undefined,"message"+(e.role==="assistant"?" assistant-entry":""));
        const markdown=renderMarkdown(document,e.text,copyMessageText);
        if(markdown)item.append(markdown);else item.textContent=e.text;
        appendMessageMeta(item,e.role==="user"?(body()?"我的原生记录":"我的原生记录 · 未调用模型"):"原生已确认回复",e.text,text=>{
          if(view!=="native-chat"||input.disabled||!currentLoaded()||shownKey!==key)return;
          insertQuote(input,text,body());
        });
        entries.append(item);
      }
      if(loaded?.window===true)entries.scrollTop=loaded.latest?entries.scrollHeight:0;
      else if (follow) entries.scrollTop = entries.scrollHeight;
      rendered=loaded;
    }
    if(active&&!bridgeBusy&&focusIntent){
      const last=$(focusIntent);if(document.activeElement===document.body||panel.contains(document.activeElement)){(last&&!last.disabled&&!last.hidden?last:refresh).focus()}focusIntent=null;
    }
    scheduleModelCheck();
    scheduleEntryRead();
  }
  function scheduleEntryRead(){
    if(!entryReadPending)return;
    if(view!=="native-chat"){entryReadPending=false;return}
    if(bridgeBusy||entryReadScheduled)return;
    // Do not nest nativeOperation/renderNative while a view is updating.
    // A navigation while another read/mutation is in flight waits for that
    // operation's actual new snapshot, not an inferred workspace selection.
    entryReadScheduled=true;
    void Promise.resolve().then(()=>{
      entryReadScheduled=false;
      if(!entryReadPending)return;
      if(view!=="native-chat"){entryReadPending=false;return}
      if(bridgeBusy)return;
      entryReadPending=false;
      const scope=currentScope();
      // Fresh older windows are valid browsing state; don't jump to latest
      // or lose a draft simply because the person returned to the page.
      // Uncertain operations still need an explicit manual readback.
      if(!bridge||bridgeUncertain||!scope||snapshot?.capabilities.modelSetup!==true||currentLoaded())return;
      void readCurrentTranscript(keyOf(scope));
    });
  }
  function readOnEntry(){entryReadPending=true;scheduleEntryRead()}
  function scheduleModelCheck(){
    if(modelTimer!==null){clearTimeout(modelTimer);modelTimer=null}
    const scope=currentScope(),m=scope?draft(keyOf(scope)).model:null;
    if(view!=="native-chat"||bridgeBusy||!waiting(m)||m.state==="requesting"||m.polls>=1200)return;
    modelTimer=setTimeout(()=>{modelTimer=null;void checkModel(true)},m.state==="admitted"&&m.polls<600&&snapshot?.capabilities.runtime===true?250:1000);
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
    if(loaded?.revision!==fresh.revision||loaded?.key!==keyOf(scope)||(windowEnabled(fresh)&&!latestLoaded(loaded))||(!status.termination&&!result)){
      if(windowEnabled(fresh))await loadLatest(fresh,scope);
      else{
        const after=known.at(-1)?.revision??0;
        if(known.length>=10000)throw Error("model transcript history bound");
        const page=await bridge.readTranscript(fresh,after,Math.min(100,10000-known.length),known,body(fresh));
        acceptPage(fresh,scope,known,page);
      }
      result=find(loaded.entries);
    }
    if(status.termination!==null){m.state=status.termination;await readProviders(fresh);return}
    if(!result&&latestLoaded(loaded))throw Error("model reply missing");
    if(result){
      if(result.role!=="assistant"||result.replyTo!==m.userMessageId||result.revision>fresh.revision)throw Error("model reply mismatch");
      m.state="completed";await readProviders(fresh);
    }
  }
  async function restoreModelFromTail(fresh,scope,box){
    if(c5Mode(fresh)||recoveryEnabled(fresh)||box.model||!fresh.capabilities.modelSetup||!body(fresh)||!latestLoaded(loaded))return;
    box.recoveryUnknown=false;
    const tail=loaded.window===true?loaded.entries.at(-1):null;
    // The actual newest assistant may refer to an earlier user outside this
    // window. Use its native-validated reply identity, never a guessed row.
    const userId=loaded.window===true?(tail?.role==="user"?tail.id:tail?.replyTo):loaded.entries.filter(e=>e.role==="user").at(-1)?.id;
    if(!userId)return;
    try{
      const status=await bridge.readModelRunStatus(fresh,userId);
      if(status){
        box.model={userMessageId:userId,profileId:status.profileId,profileRevision:status.profileRevision,runId:status.runId,state:"admitted",status,polls:0,cancelRequested:false,cancelUnknown:false};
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
      try{await loadLatest(fresh,nextScope)}catch{loaded=null}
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
  function readCurrentTranscript(entryKey){
    return nativeOperation(async()=>{
      const fresh=await bridge.snapshot(),scope=transcriptScope(fresh);
      // Only the selected scope observed at explicit page entry grants an
      // automatic read. A concurrent scope change must not reveal another
      // workspace's transcript. Manual Refresh retains its existing semantics.
      if(entryKey!==undefined){
        if(view!=="native-chat")return fresh;
        if(fresh.capabilities.modelSetup!==true||keyOf(scope)!==entryKey)throw Error("native chat entry scope changed");
      }
      const box=scope?draft(keyOf(scope)):null;
      // Provider metadata is unavailable during unresolved model admission.
      // Do not erase a confirmed active selection or block transcript/status reads.
      if(!waveConflict(fresh)&&!c5ProviderReadBlocked(fresh)&&(!waiting(box?.model)||recoveryEnabled(fresh)))await readProviders(fresh);
      if(scope){
        if(entryKey!==undefined&&view!=="native-chat")return fresh;
        await readRecovery(fresh,scope,box);
        if(entryKey!==undefined&&view!=="native-chat")return fresh;
        await loadLatest(fresh,scope);
        if(!recoveryEnabled(fresh)&&box.model&&waiting(box.model)){try{await readModel(fresh,scope,box.model)}catch{box.model.status=null;box.model.state="unknown"}}
        else await restoreModelFromTail(fresh,scope,box);
      }
      return fresh;
    });
  }
  refresh.onclick=()=>{
    const scope=currentScope();if(scope){const box=draft(keyOf(scope));box.savedSendMessage="";box.savedSendBlocked=false;}
    return readCurrentTranscript();
  };
  more.onclick=()=>{
    const s=snapshot,scope=currentScope(),known=loaded;
    if(!scope||!currentLoaded()||bridgeBusy)return;
    if(known.window===true){
      const box=draft(keyOf(scope));
      if(known.older===null||box.pending||waiting(box.model))return;
      return nativeOperation(async()=>{
        const page=await bridge.readTranscriptWindow(s,known.older,100,body(s));
        if(JSON.stringify(page.tail)!==JSON.stringify(known.tail))throw Error("transcript tail identity changed");
        acceptWindow(s,scope,known.older,page);return s;
      });
    }
    if(known.next===null||known.entries.length>=10000)return;
    return nativeOperation(async()=>{const page=await bridge.readTranscript(s,known.next,Math.min(100,10000-known.entries.length),known.entries,body(s));acceptPage(s,scope,known.entries,page);await restoreModelFromTail(s,scope,draft(keyOf(scope)));return s});
  };
  latestButton.onclick=()=>{if(!latestButton.hidden&&!latestButton.disabled)return refresh.onclick()};
  input.oninput=()=>{if(shownKey&&!input.disabled){draft(shownKey).text=input.value;update()}};
  // Shared existing native send boundary: one scoped user ID, one native
  // consent and admission command. Neither caller can replay an uncertain run.
  async function dispatchSavedUser(fresh,scope,box,userId,selected,profile){
    const m={userMessageId:userId,profileId:profile.id,profileRevision:profile.revision,runId:null,state:"requesting",status:null,polls:0,cancelRequested:false,cancelUnknown:false};
    box.model=m;box.savedSendMessage="";box.savedSendBlocked=false;
    try{
      const result=await bridge.sendModelMessage(fresh,userId,selected);
      if(result.status==="admitted"){m.runId=result.runId;m.state="admitted"}
      else m.state=result.status;
      const actual=await bridge.snapshot();
      if(keyOf(transcriptScope(actual))!==keyOf(scope)||(result.status==="admitted"&&actual.revision<result.revision))throw Error("model admission unconfirmed");
      return actual;
    }catch{m.status=null;m.state="unknown";throw Error("model outcome unconfirmed")}
  }
  function submit(toModel){
    const s=snapshot,scope=currentScope(),known=loaded,selected=providers,profile=activeModelProfile(selected);
    if(c5Mode()||waveConflict()||!scope||!currentLoaded()||!latestLoaded(known)||bridgeBusy||bridgeUncertain||save.disabled||(toModel&&(!profile||send.disabled)))return;
    const box=draft(keyOf(scope));if(box.pending||waiting(box.model))return;
    let text;try{text=transcriptText(box.text,body())}catch{return}
    return nativeOperation(async()=>{
      box.savedSendMessage="";box.pending={text,receipt:null};
      const receipt=await bridge.appendUserMessage(s,text,body());box.pending.receipt=receipt;
      const fresh=await bridge.snapshot(),nextScope=transcriptScope(fresh);
      if(keyOf(nextScope)!==keyOf(scope)||fresh.revision<receipt.revision)throw Error("transcript scope or revision changed");
      if(windowEnabled(fresh))await loadLatest(fresh,scope);
      else{
        const prior=known.entries,after=prior.at(-1)?.revision??0;
        const page=await bridge.readTranscript(fresh,after,100,prior,body());
        acceptPage(fresh,scope,prior,page);
      }
      if(!toModel)return fresh;
      // Never send until this exact new user row has been read back.
      if(box.pending||!latestLoaded(loaded)||(loaded.window===true&&(loaded.tail?.id!==receipt.messageId||loaded.tail.revision!==receipt.revision))||!loaded.entries.some(e=>e.id===receipt.messageId&&e.revision===receipt.revision&&e.role==="user"&&e.replyTo===null&&e.text===text))throw Error("user record unconfirmed");
      return dispatchSavedUser(fresh,scope,box,receipt.messageId,selected,profile);
    },{mutation:true,label:toModel?"发送模型消息":"保存原生记录"});
  }
  $("transcript-form").onsubmit=e=>{e.preventDefault();return submit(false)};
  send.onclick=()=>submit(true);
  sendSaved.onclick=()=>{
    const s=snapshot,scope=currentScope(),known=loaded,selected=providers,profile=activeModelProfile(selected);
    if(c5Mode()||waveConflict()||sendSaved.hidden||sendSaved.disabled||!scope||!currentLoaded()||!profile||bridgeBusy||bridgeUncertain)return;
    const box=draft(keyOf(scope)),row=savedUser(box,known);
    if(!row||recoveryBlocked(s,box)||s.runs.some(r=>r.phase!=="closed"))return;
    return nativeOperation(async()=>{
      box.savedSendMessage="";
      let fresh=s,actual,actualProfile;
      try{
        fresh=await bridge.snapshot();
        if(view!=="native-chat"||keyOf(transcriptScope(fresh))!==keyOf(scope)||fresh.revision!==s.revision||
          !fresh.capabilities.runtime||!fresh.capabilities.modelSetup||fresh.runs.some(r=>r.phase!=="closed"))throw Error("saved message scope changed");
        actual=await readProviders(fresh);actualProfile=activeModelProfile(actual);
        if(!actualProfile||actual.catalogRevision!==selected.catalogRevision||actualProfile.id!==profile.id||
          actualProfile.revision!==profile.revision||actualProfile.model!==profile.model)throw Error("model changed");
        // Re-read the exact tail without discarding earlier paginated history.
        if(windowEnabled(fresh))await loadLatest(fresh,scope);
        else{
          const prior=known.entries.slice(0,-1),after=prior.at(-1)?.revision??0;
          const page=await bridge.readTranscript(fresh,after,1,prior,body(fresh));
          acceptPage(fresh,scope,prior,page);
        }
        if(!sameUser(row,savedUser(box,loaded)))throw Error("saved row changed");
        const priorRun=await bridge.readModelRunStatus(fresh,row.id);
        if(priorRun!==null){
          // An existing binding is not a new send opportunity. Display its
          // actual status/result; never attempt a second dispatch.
          box.model={userMessageId:row.id,profileId:priorRun.profileId,profileRevision:priorRun.profileRevision,runId:priorRun.runId,
            state:"admitted",status:priorRun,polls:0,cancelRequested:priorRun.cancelRequested,cancelUnknown:false};
          try{await readModel(fresh,scope,box.model)}catch{box.model.status=null;box.model.state="unknown"}
          box.savedSendMessage="此消息已有原生运行记录，仅核对状态，不会重新发送。";
          return fresh;
        }
        if(view!=="native-chat")throw Error("saved message view changed");
      }catch{
        box.savedSendBlocked=true;
        box.savedSendMessage="已保存消息尚未核验，本次未发送。请重新读取当前记录与模型配置。";
        return fresh;
      }
      // Only this explicit click and the exact null-binding readback can
      // enter the existing native consent route; no second append operation.
      return dispatchSavedUser(fresh,scope,box,row.id,actual,actualProfile);
    },{mutation:true,label:"发送已保存消息"});
  };
  openModelSettings.onclick=()=>{
    if(openModelSettings.hidden||openModelSettings.disabled)return;
    show("settings");
    if(typeof syncSettingsStatus==="function")syncSettingsStatus("providers");
    const focus=profileSettingsFocus();
    focus.focus();
  };
  function profileSettingsFocus(){
    const enable=$("provider-enable"),choice=$("provider-choice"),controls=$("provider-controls"),
      endpoint=$("provider-endpoint");
    // Focus the next real, enabled control for this read-back session.
    // Reopening a saved configuration never implicitly connects or provides a key.
    if(providers?.runtimeEnabled===false&&!enable.hidden&&!enable.disabled)return enable;
    if(providers?.runtimeEnabled===true&&!controls.hidden){
      const selectable=providers.profiles.some(p=>p.state==="enabled"&&p.transport!=="unavailable");
      if(selectable&&!choice.disabled)return choice;
      if(!endpoint.disabled)return endpoint;
    }
    return $("provider-refresh");
  }
  openWorkspaces.onclick=()=>{
    if(openWorkspaces.hidden||openWorkspaces.disabled||bridgeBusy)return;
    show("team");
    // Prior-run recovery may be read-only on an older host lacking workspace
    // management; preserve navigation to the real review panel in that case.
    if(snapshot?.capabilities.workspaces===true){
      const field=$(snapshot.workspaces.length?"native-workspace-choice":"native-workspace-title");
      if(field&&!field.disabled)field.focus();
    }
  };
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
  input.onkeydown=e=>{if(!e.isComposing&&e.key==="Enter"&&(e.ctrlKey||e.metaKey)){e.preventDefault();if(!send.hidden){if(!send.disabled)send.click()}else $("transcript-form").requestSubmit()}};
  reconcile.onclick=()=>{const scope=currentScope();if(!scope||!currentLoaded()||loaded.next!==null||bridgeBusy)return;const box=draft(keyOf(scope));if(!box.pending)return;box.pending=null;box.text="";update();notify("已人工清除待确认草稿，未重发。")};
  return {update,refresh:()=>refresh.onclick(),readOnEntry,hasActiveModel:()=>recoveryEnabled(snapshot)?[...states.values()].some(box=>!!box.recoveryPending)||!!(currentScope()&&recoveryBlocked(snapshot,draft(keyOf(currentScope())))): [...states.values()].some(box=>waiting(box.model)||box.recoveryUnknown)};
}

/** Separate durable catalog UI. Never creates browser-local task records or
 * replays a possibly admitted edit. All permissions come from the native host. */
function createTeamCatalogView(){
  const panel=$("team-catalog"),board=$("catalog-board"),editor=$("catalog-editor"),refresh=$("catalog-refresh"),reconcile=$("catalog-reconcile"),
    setupPanel=$("team-setup"),setupRefresh=$("team-setup-refresh"),setupEnable=$("team-setup-enable");
  const drafts=new Map();
  let loaded=null,rendered=null,renderedDraft=null,renderedLocked=null,shownKey=null,focusId=null;
  let teamSetup=null,setupUnknown=false,teamMutationUnknown=false,setupMessage="";
  const ordinary=()=>snapshot?.capabilities?.teamSetup===true;
  const manualEnabled=()=>snapshot?.capabilities?.teamManualLifecycle===true;
  const durableBusy=()=>waveConflict()||c5TeamBlocked()||ordinary()&&snapshot.runs.some(r=>r.phase!=="closed");
  const sessionUncertain=()=>ordinary()&&providers?.sessionUncertain===true;
  const setupFresh=()=>ordinary()&&teamSetup?.revision===snapshot.revision&&
    teamSetup.runtimeEnabled===snapshot.capabilities.runtime&&teamSetup.teamEnabled===
      (snapshot.capabilities.teamCatalog===true&&snapshot.capabilities.teamManualLifecycle===true);
  const setupLocked=()=>bridgeBusy||bridgeUncertain||setupUnknown||teamMutationUnknown||actionUnknown||sessionUncertain()||
    !setupFresh()||teamSetup.teamEnabled||teamSetup.runtimeEnabled||durableBusy()||!!transcriptView?.hasActiveModel();
  // Initial setup belongs before the potentially long run history. Keep
  // existing enabled-team layout and real DOM/keyboard order, without any
  // implicit read or enable. Move only when the authoritative state changes.
  function placeSetup(first){
    const heading=$("runs-heading"),runs=$("native-teams");
    if(first?setupPanel.nextElementSibling===heading:runs.nextElementSibling===setupPanel)return;
    const active=setupPanel.contains(document.activeElement)?document.activeElement:null;
    if(first)heading.before(setupPanel);else runs.after(setupPanel);
    if(active&&!active.hidden&&!active.disabled)active.focus({preventScroll:true});
  }
  function updateSetup(){
    setupPanel.hidden=!ordinary();
    if(!ordinary()){setupEnable.hidden=true;setupEnable.disabled=true;placeSetup(false);return}
    setupPanel.setAttribute("aria-busy",String(bridgeBusy));
    setupRefresh.disabled=bridgeBusy;
    setupEnable.hidden=!setupFresh()||teamSetup.teamEnabled;
    setupEnable.disabled=setupLocked()||setupEnable.hidden;
    $("team-setup-status").textContent=bridgeBusy?"等待读取原生团队设置…":
      setupUnknown||teamMutationUnknown||actionUnknown||sessionUncertain()?"上次团队操作结果或会话未确认。请读取核对并重启应用，系统不会重试。":
      !setupFresh()?"请读取当前原生团队设置。":teamSetup.teamEnabled?(setupMessage||"团队目录已启用。不会自动启动智能体。"):
      teamSetup.runtimeEnabled?"模型服务已启用。请重启应用并先启用团队，再启用模型服务。":
      durableBusy()?"仍有未结束的原生任务，请核对后再启用团队。":setupMessage||"需要原生确认后启用团队目录。";
    placeSetup(snapshot.capabilities.teamCatalog!==true||!manualEnabled());
  }
  setupRefresh.onclick=()=>{
    if(!ordinary()||bridgeBusy)return;
    setupMessage="";
    return nativeOperation(async()=>{
      const next=await bridge.snapshot();
      teamSetup=null;
      if(next.capabilities.teamSetup===true)teamSetup=await bridge.teamCatalogSetup(next);
      return next;
    });
  };
  setupEnable.onclick=()=>{
    if(setupLocked()||setupEnable.hidden||setupEnable.disabled)return;
    const before=snapshot,known=teamSetup;setupMessage="";
    return nativeOperation(async()=>{
      teamSetup=null;
      try{
        const receipt=await bridge.enableTeamCatalog(before,known);
        const next=await bridge.snapshot(),actual=await bridge.teamCatalogSetup(next);
        if(next.revision!==receipt.revision||actual.revision!==receipt.revision||
          actual.bodyStorage!==receipt.bodyStorage||actual.teamStorage!==receipt.teamStorage||
          actual.teamEnabled!==receipt.teamEnabled||actual.runtimeEnabled!==false)throw Error("team setup readback mismatch");
        teamSetup=actual;
        setupMessage=receipt.status==="enabled"?"原生团队目录已启用。请读取所选工作区目录。":"未批准启用团队目录。";
        // Team-first activation can migrate body storage at the same catalog
        // revision. Read the new model setup facts without activating a model.
        if(receipt.status==="enabled")await readProviders(next);
        return next;
      }catch{setupUnknown=true;throw Error("team setup outcome unconfirmed")}
    },{mutation:true,label:"启用原生团队"});
  };
  const keyOf=s=>s?s.workspaceId+":"+s.workspaceEpoch:null;
  const scope=()=>teamCatalogScope(snapshot);
  const fresh=()=>loaded&&keyOf(loaded)===shownKey&&loaded.revision===snapshot?.revision;
  const draft=()=>drafts.get(shownKey);
  const locked=()=>bridgeBusy||bridgeUncertain||!fresh()||durableBusy()||sessionUncertain()||setupUnknown||teamMutationUnknown||executionUnknown||actionUnknown||!!draft()?.pending||!!(draft()&&draft().revision!==loaded?.revision);
  // Optional binding setup lives in the existing team view and reuses the
  // authoritative catalog snapshot. A profile binding is not an agent run.
  let executionSetup=null,bindings=null,bindingProviders=null,executionUnknown=false,executionMessage="",bindingRendered=null;
  const executionPanel=$("team-execution-setup"),executionRefresh=$("team-execution-refresh"),executionEnable=$("team-execution-enable"),
    bindingPanel=$("team-member-profiles"),bindingRead=$("team-member-profiles-refresh"),bindingForm=$("team-member-profile-form"),
    memberChoice=$("team-member-choice"),profileChoice=$("team-profile-choice"),bindingSave=$("team-member-profile-save");
  const executionAvailable=()=>snapshot?.capabilities?.teamExecutionSetup===true;
  const executionFresh=()=>executionAvailable()&&executionSetup?.revision===snapshot.revision&&
    executionSetup.teamEnabled===(snapshot.capabilities.teamCatalog===true&&snapshot.capabilities.teamManualLifecycle===true)&&executionSetup.runtimeEnabled===snapshot.capabilities.runtime;
  const executionLocked=()=>bridgeBusy||bridgeUncertain||executionUnknown||actionUnknown||setupUnknown||teamMutationUnknown||sessionUncertain()||durableBusy()||!!transcriptView?.hasActiveModel();
  const bindingsFresh=()=>executionFresh()&&executionSetup.executionSetupEnabled&&fresh()&&bindings?.revision===snapshot.revision&&keyOf(bindings)===shownKey;
  const profileFresh=()=>bindingsFresh()&&executionSetup.runtimeEnabled&&bindingProviders?.runtimeEnabled===true&&bindingProviders.sessionUncertain===false&&providers?.runtimeEnabled===true&&providers.sessionUncertain===false&&providers.catalogRevision===bindingProviders.catalogRevision;
  function rebindAllowed(member,profile){
    if(!c5Reactivation())return true;
    const active=activeModelProfile(bindingProviders),prior=bindings?.bindings.find(row=>row.memberId===member?.id);
    return !!member&&!!profile&&!!active&&!!prior&&profile.projectReactivationEligible===true&&active.id===profile.id&&active.revision===profile.revision&&
      prior.memberRevision===member.configRevision&&prior.profileId===profile.id&&prior.model===profile.model&&
      prior.profileRevision<profile.revision&&prior.providerCatalogRevision<=bindingProviders.catalogRevision;
  }
  const memberTarget=()=>loaded?.members.find(m=>m.id===memberChoice.value&&m.kind==="agent-seat"),
    profileTarget=()=>bindingProviders?.profiles.find(p=>p.id===profileChoice.value&&p.state==="enabled"&&p.transport!=="unavailable");
  function sameCurrentBinding(member,profile,prior){
    return !!prior&&prior.memberRevision===member.configRevision&&prior.providerCatalogRevision===bindingProviders.catalogRevision&&
      prior.profileId===profile.id&&prior.profileRevision===profile.revision&&prior.model===profile.model;
  }
  function updateExecution(){
    executionPanel.hidden=!executionAvailable();
    bindingPanel.hidden=!executionAvailable()||!scope();
    if(!executionAvailable()){executionEnable.hidden=true;executionEnable.disabled=true;bindingSave.disabled=true;return}
    executionRefresh.disabled=bridgeBusy;
    executionEnable.hidden=!executionFresh()||!executionSetup.teamEnabled||executionSetup.executionSetupEnabled;
    executionEnable.disabled=executionEnable.hidden||executionLocked()||executionSetup?.runtimeEnabled;
    $("team-execution-status").textContent=bridgeBusy?"等待读取原生执行配置…":executionUnknown||sessionUncertain()?"配置操作结果尚未核验。可读取核对；不会重试，请重启后再操作。":
      !executionFresh()?"读取当前原生执行配置。":!executionSetup.teamEnabled?"请先启用原生团队目录。":
      executionSetup.executionSetupEnabled?(executionMessage||"执行配置已启用；仅绑定成员和模型，不启动任务。"):
      executionSetup.runtimeEnabled?"模型服务已启用。请重启，按团队目录 → 执行配置 → 模型服务的顺序启用。":
      executionMessage||"启用执行配置需要原生确认，不会启动智能体。";
    bindingRead.disabled=bridgeBusy||!executionAvailable()||!scope();
    bindingPanel.hidden=!executionAvailable()||!scope()||executionSetup?.executionSetupEnabled!==true;
    const freshBindings=bindingsFresh(),freshProfiles=profileFresh(),reactivation=c5Reactivation();
    if(!bindingPanel.hidden){
      $("team-member-profiles-status").textContent=executionUnknown?"绑定操作结果尚未核验。仅可读取，不会自动重试。":!freshBindings?"请读取当前工作区的成员绑定。":
        !freshProfiles?"已读取成员绑定。启用模型服务并读取模型配置后，可选择已启用的配置。":executionMessage||
        (reactivation?(!activeModelProfile(bindingProviders)?"请先在模型设置明确重新启用原生核验的既有配置，再读取成员绑定。":
          loaded.members.some(member=>member.kind==="agent-seat"&&rebindAllowed(member,activeModelProfile(bindingProviders)))?"仅可更新现有同一席位、同一已启用模型的较新代次绑定；仍需原生确认。":"当前没有需更新且符合条件的同一路由成员绑定。"):null)||
        (!loaded.members.some(m=>m.kind==="agent-seat")?"请先在成员目录中创建计划智能体席位。":!bindingProviders.profiles.some(p=>p.state==="enabled"&&p.transport!=="unavailable")?"没有已启用的模型配置，请先到模型设置中配置。":"当前工作区的绑定只记录配置，不连接模型或启动智能体。");
      const signature=[loaded,bindings,bindingProviders,freshBindings,freshProfiles,shownKey,reactivation];
      if(!bindingRendered?.every((v,i)=>v===signature[i])){
        const previousMember=memberChoice.value,previousProfile=profileChoice.value,list=$("team-member-profile-list");
        list.replaceChildren();memberChoice.replaceChildren();profileChoice.replaceChildren();
        const option=(control,id,text)=>{const o=el("option",text);o.value=id;control.append(o)};
        option(memberChoice,"","选择计划智能体席位");option(profileChoice,"","选择已启用的模型配置");
        for(const m of freshBindings?loaded.members.filter(m=>m.kind==="agent-seat"):[]){
          if(!reactivation||freshProfiles&&rebindAllowed(m,activeModelProfile(bindingProviders)))option(memberChoice,m.id,m.name+" · #"+m.id);
          const row=bindings.bindings.find(b=>b.memberId===m.id),item=el("li");
          const current=freshProfiles&&row?bindingProviders.profiles.find(p=>p.id===row.profileId&&p.state==="enabled"&&p.transport!=="unavailable"):null;
          const matches=current&&sameCurrentBinding(m,current,row);
          item.append(el("strong",m.name+" · #"+m.id),el("p",row?row.model+" · #"+row.profileId+" / v"+row.profileRevision+
            (matches?" · 配置已记录，启动前仍需核验":" · 历史绑定，需重新核验"):"尚未绑定模型配置"));list.append(item);
        }
        for(const row of freshBindings?bindings.bindings:[])if(!loaded.members.some(m=>m.id===row.memberId&&m.kind==="agent-seat"))
          list.append(el("li","历史绑定 · 成员 #"+row.memberId+" · "+row.model+" · 需重新核验"));
        if(!list.children.length)list.append(el("li",freshBindings?"暂无计划智能体席位。请在成员目录中创建席位。":"尚未核验当前工作区的绑定。","section-hint"));
        for(const p of freshProfiles?bindingProviders.profiles.filter(p=>p.state==="enabled"&&p.transport!=="unavailable"&&
          (!reactivation||p.projectReactivationEligible===true&&activeModelProfile(bindingProviders)?.id===p.id)):[])
          option(profileChoice,p.id,p.model+" · #"+p.id+" / v"+p.revision);
        memberChoice.value=freshBindings&&loaded.members.some(m=>m.kind==="agent-seat"&&m.id===previousMember&&(!reactivation||rebindAllowed(m,activeModelProfile(bindingProviders))))?previousMember:"";
        profileChoice.value=freshProfiles&&bindingProviders.profiles.some(p=>p.state==="enabled"&&p.transport!=="unavailable"&&p.id===previousProfile&&(!reactivation||p.projectReactivationEligible===true&&activeModelProfile(bindingProviders)?.id===p.id))?previousProfile:"";
        bindingRendered=signature;
      }
    }
    const locked=executionLocked()||!freshProfiles||!!draft();
    memberChoice.disabled=profileChoice.disabled=locked;
    const member=memberTarget(),profile=profileTarget(),prior=bindings?.bindings.find(b=>b.memberId===member?.id);
    bindingSave.disabled=locked||!member||!profile||!rebindAllowed(member,profile)||sameCurrentBinding(member,profile,prior);
  }
  async function readExecution(next,readBindings){
    executionSetup=await bridge.teamExecutionSetup(next);
    bindings=null;bindingProviders=null;
    if(readBindings&&executionSetup.executionSetupEnabled&&teamCatalogScope(next)){
      // Reuse the same team catalog view, never maintain a separate member model.
      loaded=await bridge.readTeamCatalog(next);
      bindings=await bridge.readTeamMemberProfiles(next,executionSetup);
      if(executionSetup.runtimeEnabled&&!waveConflict(next)&&!c5ProviderReadBlocked(next)&&!next.runs.some(r=>r.phase!=="closed")){
        bindingProviders=await readProviders(next)
      }
    }
  }
  executionRefresh.onclick=()=>{
    if(!executionAvailable()||bridgeBusy)return;executionMessage="";
    return nativeOperation(async()=>{const next=await bridge.snapshot();executionSetup=null;bindings=null;bindingProviders=null;
      if(next.capabilities.teamExecutionSetup===true)await readExecution(next,false);return next});
  };
  executionEnable.onclick=()=>{
    if(executionEnable.hidden||executionEnable.disabled||executionLocked())return;
    const before=snapshot,known=executionSetup;
    return nativeOperation(async()=>{
      try{
        const receipt=await bridge.enableTeamExecutionSetup(before,known),next=await bridge.snapshot();
        if(next.capabilities.teamExecutionSetup!==true||next.revision!==known.revision)throw Error();
        const actual=await bridge.teamExecutionSetup(next);
        if(actual.revision!==receipt.revision||actual.teamEnabled!==known.teamEnabled||actual.runtimeEnabled!==known.runtimeEnabled||
          actual.executionStorage!==receipt.executionStorage||actual.executionSetupEnabled!==(receipt.status==="enabled"))throw Error();
        executionSetup=actual;bindings=null;bindingProviders=null;
        executionMessage=receipt.status==="enabled"?"执行配置已启用；现在可启用模型服务，再读取成员绑定。":"未批准启用执行配置。";
        return next;
      }catch{executionUnknown=true;throw Error("execution setup outcome unconfirmed")}
    },{mutation:true,label:"启用团队执行配置"});
  };
  bindingRead.onclick=()=>{
    if(bindingRead.disabled||!executionAvailable()||bridgeBusy)return;executionMessage="";
    return nativeOperation(async()=>{const next=await bridge.snapshot();if(next.capabilities.teamExecutionSetup!==true)throw Error();
      await readExecution(next,true);return next});
  };
  memberChoice.onchange=profileChoice.onchange=updateExecution;
  bindingForm.onsubmit=e=>{
    e.preventDefault();if(bindingSave.disabled||executionLocked()||!profileFresh()||!!draft())return;
    const before=snapshot,setup=executionSetup,catalog=loaded,prior=bindings,known=bindingProviders,member=memberTarget(),profile=profileTarget();
    if(!member||!profile||!rebindAllowed(member,profile))return;
    return nativeOperation(async()=>{
      try{
        const receipt=await bridge.bindTeamMemberProfile(before,setup,catalog,prior,known,member.id,profile.id),next=await bridge.snapshot();
        if(next.revision!==receipt.revision||keyOf(teamCatalogScope(next))!==keyOf(prior)||next.capabilities.teamExecutionSetup!==true)throw Error();
        await readExecution(next,true);
        if(!bindingProviders||!teamMemberBindingReadback(prior,bindings,receipt)||
          JSON.stringify(loaded.members)!==JSON.stringify(catalog.members)||JSON.stringify(loaded.tasks)!==JSON.stringify(catalog.tasks)||
          JSON.stringify(bindingProviders)!==JSON.stringify(known))throw Error();
        executionMessage=receipt.status==="bound"?"成员模型绑定已核验；启动前仍需重新核验，尚未运行。":"未批准绑定成员模型配置。";
        return next;
      }catch{executionUnknown=true;throw Error("member binding outcome unconfirmed")}
    },{mutation:true,label:"绑定成员模型配置"});
  };
  // This is deliberately a single selected task's readback, not an independent
  // catalog or optimistic run queue. No action is offered on setup-only builds.
  let actionTask=null,actionRead=null,actionUnknown=false,actionMessage="",renderedAction=null,priorTeam=null,priorScopeKey=null,priorMessage="";
  // Follow only the selected, already verified live run. The team wire
  // has no streaming preview; only actual typed phase/result readback.
  let followTimer=null,followKey=null,followCount=0,followStopped=false,followMessage="";
  const clearFollow=()=>{if(followTimer!==null){clearTimeout(followTimer);followTimer=null}};
  const resetFollow=()=>{clearFollow();followKey=null;followCount=0;followStopped=false;followMessage=""};
  const actionScope=()=>teamActionScope(snapshot);
  const actionAvailable=()=>!!actionScope();
  const actionFresh=()=>actionRead?.revision===snapshot?.revision&&actionRead?.key===keyOf(actionScope())&&actionRead?.taskId===actionTask;
  // Provider activation/disconnect uses a separate catalog revision (a
  // disconnect doesn't even advance it). Never reuse a previously proven
  // task admission eligibility after that actual connection changed.
  function activeEligibility(info){return actionFresh()&&matchesActiveEligibility(info)}
  function matchesActiveEligibility(info){
    if(!info?.eligible||!providers)return false;
    const active=activeModelProfile(providers),e=info.eligible;
    return !!active&&providers.catalogRevision===e.providerCatalogRevision&&
      active.id===e.profileId&&active.revision===e.profileRevision&&active.model===e.model;
  }
  const actionLock=()=>bridgeBusy||bridgeUncertain||actionUnknown||sessionUncertain()||setupUnknown||teamMutationUnknown||executionUnknown||!!draft();
  function exactRun(a,b){return !!a&&!!b&&a.taskId===b.taskId&&a.runId===b.runId&&a.profileId===b.profileId&&a.profileRevision===b.profileRevision&&a.model===b.model}
  function sameOutcome(a,b){return a===null?b===null:exactRun(a,b)&&a.phase===b.phase&&a.cancelRequested===b.cancelRequested&&a.termination===b.termination&&JSON.stringify(a.result)===JSON.stringify(b.result)}
  async function readTask(next,taskId,withPrerequisites){
    const as=teamActionScope(next);if(!as)throw Error();
    const row=await bridge.readTeamExecution(next,taskId);
    if(withPrerequisites&&next.capabilities.teamCatalog===true&&!waveConflict(next)&&!next.runs.some(r=>r.phase!=="closed"))await readExecution(next,true);
    return taskEligibility(next,taskId,row,withPrerequisites,dep=>bridge.readTeamExecution(next,dep));
  }
  async function taskEligibility(next,taskId,row,withPrerequisites,readDependency){
    const as=teamActionScope(next);if(!as)throw Error();
    let eligible=null,blocker=null;
    const busy=waveConflict(next)||next.runs.some(r=>r.phase!=="closed");
    if(withPrerequisites&&row===null){
      const task=loaded?.tasks.find(t=>t.id===taskId&&t.kind==="planned-execution"),
        member=loaded?.members.find(m=>m.id===task?.assignee&&m.kind==="agent-seat"),
        profile=activeModelProfile(bindingProviders),binding=bindings?.bindings.find(b=>b.memberId===member?.id);
      // Only describe prerequisites witnessed by this actual scoped read.
      // Catalog labels alone are not evidence of execution eligibility.
      if(busy)blocker={kind:"busy"};
      else if(!executionSetup?.executionSetupEnabled)blocker={kind:"setup"};
      else if(!task)blocker={kind:"unverified"};
      else if(!member)blocker={kind:"assignment"};
      else if(!next.capabilities.runtime)blocker={kind:"model"};
      else if(!bindingProviders||bindingProviders.sessionUncertain===true)blocker={kind:"model-unverified"};
      else if(!profile)blocker={kind:"model"};
      else if(!binding||!sameCurrentBinding(member,profile,binding))
        blocker={kind:"binding",memberId:member.id};
      else {
        // A planned dependency only counts when its own durable actual result
        // was accepted. The catalog's old prerequisite-only label is not proof.
        for(const dep of task.dependencies){
          const other=loaded.tasks.find(t=>t.id===dep);
          if(other?.kind==="human-manual"){
            if(other.manualCompletedRevision===null)blocker={kind:"human-dependency",taskId:dep};
          }else if(other?.kind==="planned-execution"){
            const actual=await readDependency(dep);
            if(!actual||actual.phase!=="closed"||actual.cancelRequested||actual.result?.review!=="accepted")
              blocker={kind:"planned-dependency",taskId:dep};
          }else blocker={kind:"unverified"};
          if(blocker)break;
        }
        if(!blocker)eligible={bindingRevision:binding.bindingRevision,providerCatalogRevision:binding.providerCatalogRevision,profileId:profile.id,profileRevision:profile.revision,model:profile.model};
      }
    }
    return {key:keyOf(as),revision:next.revision,taskId,row,eligible,blocker};
  }
  function followable(){
    const row=actionRead?.row;
    if(view!=="team"||document.hidden||actionLock()||!actionFresh()||waveOwnsRow(row)||
      !snapshot?.capabilities?.runtime||row?.phase!=="dispatch-uncertain")return null;
    return [actionRead.key,row.taskId,row.runId,row.profileId,row.profileRevision].join(":");
  }
  function updateFollow(){
    const key=followable();
    if(!key){clearFollow();return}
    if(followKey!==key){resetFollow();followKey=key}
    if(followStopped||followCount>=60||followTimer!==null)return;
    followTimer=setTimeout(()=>{
      followTimer=null;
      if(followable()!==key||followKey!==key||followStopped)return;
      ++followCount;
      const before=snapshot,known=actionRead,priorLoaded=loaded;
      void nativeOperation(async()=>{
        try{
          const next=await bridge.snapshot(),nextScope=teamActionScope(next);
          if(keyOf(nextScope)!==known.key||next.revision<before.revision||!next.capabilities.runtime)throw Error();
          const actual=await readTask(next,known.taskId,true);
          if(!teamRunContinuity(known.row,actual.row)||!["dispatch-uncertain","closed"].includes(actual.row.phase))throw Error();
          if(next.capabilities.teamCatalog===true)loaded=await bridge.readTeamCatalog(next);
          actionRead=actual;
          followMessage=actual.row.phase==="closed"?"":followCount>=60?
            "自动核对已达上限；请手动刷新运行状态。":"";
          if(actual.row.phase==="closed")actionMessage="已核验实际运行结束状态。";
          return next;
        }catch{
          // No automatic retry after an uncertain observation, no replay
          // of any action, and do not present a stale row as current.
          loaded=priorLoaded;actionRead=null;actionMessage="";
          executionSetup=null;bindings=null;bindingProviders=null;
          followStopped=true;followMessage="自动核对未完成。请手动刷新运行状态；不会重发请求。";
          return before;
        }
      });
    },2000);
  }
  async function refreshTask(taskId){
    if(!actionAvailable()||bridgeBusy)return;
    resetFollow();
    const prior=waveRead?.infos.find(info=>info.taskId===taskId)?.row??(actionTask===taskId?actionRead?.row:null);
    actionTask=taskId;actionRead=null;actionMessage="";
    return nativeOperation(async()=>{const next=await bridge.snapshot();const as=teamActionScope(next);
      if(!as||keyOf(as)!==keyOf(actionScope()))throw Error();
      if(next.capabilities.teamCatalog===true)loaded=await bridge.readTeamCatalog(next);
      const actual=await readTask(next,taskId,true);
      if(prior&&!teamRunContinuity(prior,actual.row)){
        stopWaveFollow("同一运行记录不一致；已停止自动核对。请读取实际状态。",true);throw Error();
      }
      actionRead=actual;return next});
  }
  async function afterTaskMutation(before,receipt,taskId){
    // A worker may commit a terminal result between the admission ACK and
    // the renderer's read. Only repeat bounded READS, never the mutation.
    for(let i=0;i<3;i++){
      const next=await bridge.snapshot();
      if(keyOf(teamActionScope(next))!==keyOf(teamActionScope(before))||next.revision<(receipt.status==="stale"?receipt.expectedRevision:receipt.revision))throw Error();
      try{
        const actual=await readTask(next,taskId,true);
        if(next.capabilities.teamCatalog===true)loaded=await bridge.readTeamCatalog(next);
        return {next,actual};
      }catch{if(i===2)throw Error()}
    }
    throw Error();
  }
  function mutateTask(kind,accept){
    if(actionLock()||!actionFresh())return;
    const before=snapshot,known=actionRead,old=known.row;
    if(kind==="send"&&(!activeEligibility(known)||old!==null||durableBusy()||!fresh()))return;
    if(kind==="cancel"&&(!old||old.phase!=="dispatch-uncertain"||old.cancelRequested||!snapshot.capabilities.runtime))return;
    if(kind==="review"&&(!old||old.phase!=="closed"||old.cancelRequested||old.result?.review!=="unreviewed"||durableBusy()||!executionFresh()||!executionSetup.executionSetupEnabled))return;
    let staleMessage="";
    return nativeOperation(async()=>{
      try{
        const receipt=kind==="send"?await bridge.sendTeamTask(before,known.taskId,known.eligible.bindingRevision):
          kind==="cancel"?await bridge.cancelTeamTask(before,old):await bridge.reviewTeamResult(before,old,accept);
        if(kind==="cancel"&&receipt.status==="stale"){
          // Native proved no cancellation write. Observe only the same run;
          // do not turn definite staleness into an unknown mutation or retry.
          staleMessage="状态已变化，本次取消未记录；请核对实际状态后重新选择。";
          try{
            const {next,actual}=await afterTaskMutation(before,receipt,known.taskId);
            if(!exactRun(old,actual.row))throw Error();
            actionRead=actual;actionMessage=staleMessage;resetFollow();return next;
          }catch{
            actionRead=null;resetFollow();
            staleMessage="本次取消未记录；实际运行状态未核验，请手动读取。";
            actionMessage=staleMessage;
            return null;
          }
        }
        const {next,actual}=await afterTaskMutation(before,receipt,known.taskId),row=actual.row;
        if(receipt.status==="denied"){
          if(next.revision!==before.revision||!sameOutcome(old,row))throw Error();
          actual.eligible=known.eligible;actionMessage="未批准本次操作。";
        }else if(kind==="send"){
          if(!row||row.runId!==receipt.runId||row.taskId!==known.taskId||row.profileId!==known.eligible.profileId||
            row.profileRevision!==known.eligible.profileRevision||row.model!==known.eligible.model)throw Error();
          actionMessage="任务运行记录已核验。请以实际结果为准。";
        }else if(kind==="cancel"){
          if(!exactRun(old,row)||!row.cancelRequested)throw Error();
          actionMessage="取消请求已记录，不代表远端已停止。";
        }else{
          if(!exactRun(old,row)||row.phase!=="closed"||row.result?.id!==old.result.id||row.result?.body!==old.result.body||
            row.result?.review!==(accept?"accepted":"rejected"))throw Error();
          actionMessage=accept?"审核接受已核验。":"审核拒绝已核验。";
        }
        actionRead=actual;resetFollow();return next;
      }catch{actionUnknown=true;throw Error("team action outcome unconfirmed")}
    },{mutation:true,label:"团队任务操作"}).then(()=>{if(staleMessage)notify(staleMessage)});
  }
  const phaseLabels={"queued":"已排队","dispatch-uncertain":"执行结果待确认","closed":"已关闭"},
    terminationLabels={"not-attempted":"未发出请求","remote-outcome-unknown":"远端结果未知","cancelled-before-dispatch":"派发前已取消"},
    reviewLabels={unreviewed:"待审核",accepted:"已接受",rejected:"已拒绝"};
  function renderTaskBlocker(t,info,detail){
    const blocker=info?.blocker;
    if(!blocker||!actionFresh()||actionUnknown)return;
    const dep=loaded?.tasks.find(item=>item.id===blocker.taskId);
    const reason={
      busy:"有未结束的原生任务，请先核对该运行。",
      setup:"尚未启用原生执行配置。",
      assignment:"请先为此任务分配计划智能体席位。",
      model:"尚无已连接的模型；请启用模型服务并连接配置。",
      "model-unverified":"当前模型配置尚未核验，请读取模型配置。",
      binding:"负责人的模型绑定缺失或不再匹配当前已连接模型，请重新绑定。",
      "human-dependency":dep?"等待人工依赖："+dep.title+" · #"+dep.id+"（尚未完成人工记录）。":"人工依赖尚未完成。",
      "planned-dependency":dep?"等待计划依赖："+dep.title+" · #"+dep.id+"（实际结果尚未获审核接受）。":"计划依赖的实际结果尚未获审核接受。",
      unverified:"当前任务条件尚未核验，请读取目录与运行状态。",
    }[blocker.kind];
    if(!reason)return;
    detail.append(el("p",reason,"section-hint"));
    const navigate=(label,handler,enabled=true)=>{
      const control=button(label,"team-action-blocker-"+t.id,()=>{
        if(actionLock()||!actionFresh()||actionRead!==info||!enabled)return;
        handler();
      });
      control.disabled=actionLock()||!enabled;detail.append(control);
    };
    if(blocker.kind==="assignment"){
      navigate("分配计划智能体席位",()=>begin("assign",t),!locked());
    }else if(["model","model-unverified"].includes(blocker.kind)&&snapshot?.capabilities?.modelSetup===true){
      navigate("前往模型配置",()=>{
        show("settings");
        if(typeof syncSettingsStatus==="function")syncSettingsStatus("providers");
        const enable=$("provider-enable"),choice=$("provider-choice"),endpoint=$("provider-endpoint");
        const target=[enable,choice,endpoint].find(field=>field&&!field.disabled&&!field.hidden&&field.getClientRects().length);
        (target??$("provider-refresh")).focus();
      });
    }else if(blocker.kind==="binding"){
      const member=loaded?.members.find(item=>item.id===blocker.memberId&&item.kind==="agent-seat");
      navigate("为负责人配置模型",()=>{
        if(!profileFresh()||!member||bindingPanel.hidden||memberChoice.disabled)return;
        bindingPanel.open=true;memberChoice.value=member.id;
        // Explicitly leave choosing and saving a model to the user.
        updateExecution();profileChoice.focus();
      },!!member&&profileFresh()&&!bindingPanel.hidden&&!memberChoice.disabled);
    }else if(blocker.kind==="setup"&&executionAvailable()){
      navigate("查看执行配置",()=>{
        const target=executionEnable.hidden||executionEnable.disabled?executionRefresh:executionEnable;
        target.focus();
      });
    }else if(blocker.kind==="planned-dependency"&&dep){
      navigate("查看依赖任务运行",()=>{void refreshTask(dep.id).finally(()=>{
        if(view==="team"&&!bridgeBusy&&actionTask===dep.id)$("team-action-read-"+dep.id)?.focus();
      })});
    }
  }
  function renderTaskActions(t,content,actions){
    if(!actionAvailable()||t.kind!=="planned-execution")return;
    const selected=actionTask===t.id,info=selected&&actionFresh()?actionRead:null,row=info?.row;
    const read=button(selected?"刷新运行状态":"查看运行状态","team-action-read-"+t.id,()=>refreshTask(t.id));
    read.disabled=bridgeBusy;actions.append(read);
    if(!selected)return;
    const detail=el("div",undefined,"team-action-detail");detail.setAttribute("role","status");
    detail.append(el("p",actionUnknown?"操作结果未确认。仅可读取，重启前不再执行变更。":info?.eligible&&!activeEligibility(info)?"当前模型连接已变更，请刷新运行状态并重新核验。":actionMessage||
      (!info?"状态已变更，请刷新。":row?"运行 #"+row.runId+" · "+phaseLabels[row.phase]:
      activeEligibility(info)?"成员、模型和依赖已核验，需原生确认后运行。":"无运行记录。请核对模型服务、成员绑定和依赖。")));
    if(followMessage)detail.append(el("p",followMessage,"section-hint"));
    else if(row?.phase==="dispatch-uncertain"&&snapshot.capabilities.runtime&&!actionUnknown)
      detail.append(el("p",waveOwnsRow(row)?waveFollowStopped?"批次自动核对已暂停；请手动读取，不重发请求。":"由本批实际状态统一核对，不重复查询单个任务。":"当前任务会自动核对实际运行状态；不会自动重试请求。","section-hint"));
    if(row){
      detail.append(el("p","模型 "+row.model+" · #"+row.profileId+" / v"+row.profileRevision+" · "+phaseLabels[row.phase]));
      if(row.cancelRequested)detail.append(el("p","已请求取消；不代表远端停止。"));
      if(row.termination)detail.append(el("p",terminationLabels[row.termination]));
      if(row.result){detail.append(el("p","结果 #"+row.result.id+" · "+reviewLabels[row.result.review]));detail.append(el("pre",row.result.body,"team-result-body"))}
      if(row.phase==="dispatch-uncertain"&&!row.cancelRequested&&snapshot.capabilities.runtime){
        const cancel=button("请求取消运行","team-action-cancel-"+t.id,()=>mutateTask("cancel"));cancel.disabled=actionLock();actions.append(cancel);
      }
      if(row.phase==="closed"&&!row.cancelRequested&&row.result?.review==="unreviewed"&&executionFresh()&&executionSetup.executionSetupEnabled){
        for(const accept of [true,false]){const control=button(accept?"接受结果":"拒绝结果","team-action-review-"+(accept?"accept-":"reject-")+t.id,()=>mutateTask("review",accept));control.disabled=actionLock()||durableBusy();actions.append(control)}
      }
    }else if(activeEligibility(info)){
      const run=button("运行任务","team-action-send-"+t.id,()=>mutateTask("send"));run.disabled=actionLock()||durableBusy();actions.append(run);
    }else renderTaskBlocker(t,info,detail);
    content.append(detail);
  }
  // An explicit bounded batch shares the existing native task catalog,
  // bindings and run status. Selection is local intent, not admission.
  const wavePanel=$("team-wave"),waveOptions=$("team-wave-options"),waveStatus=$("team-wave-status"),
    waveVerify=$("team-wave-verify"),waveSend=$("team-wave-send"),waveClear=$("team-wave-clear"),waveResults=$("team-wave-results");
  let waveKey=null,waveSelection=[],waveRead=null,waveReceipt=null,waveExpected=null,waveUnknown=false,waveMessage="",waveRender=null;
  let waveTimer=null,waveFollowPin=null,waveFollowCount=0,waveFollowStopped=false,waveFollowMessage="",waveObservationFailed=false;
  const clearWaveTimer=()=>{if(waveTimer!==null){clearTimeout(waveTimer);waveTimer=null}};
  const resetWaveFollow=()=>{clearWaveTimer();waveFollowPin=null;waveFollowCount=0;waveFollowStopped=false;waveFollowMessage="";waveObservationFailed=false;};
  function stopWaveFollow(message,observationFailed=false){
    clearWaveTimer();waveFollowStopped=true;waveFollowMessage=message;
    if(observationFailed)waveObservationFailed=true;
  }

  const waveScope=s=>s?.capabilities?.teamExecutionWave===true&&s.capabilities.teamCatalog===true?teamWaveScope(s):null;
  const waveAvailable=()=>!!waveScope(snapshot);
  const matchingSelection=ids=>ids.length===waveSelection.length&&ids.every((id,i)=>id===waveSelection[i]);
  const waveFresh=()=>!waveObservationFailed&&waveRead?.revision===snapshot?.revision&&waveRead.key===keyOf(waveScope(snapshot))&&matchingSelection(waveRead.ids);
  const waveReady=()=>waveAvailable()&&waveFresh()&&!waveReceipt&&!waveUnknown&&!actionLock()&&!durableBusy()&&fresh()&&
    snapshot.capabilities.runtime===true&&executionFresh()&&executionSetup.executionSetupEnabled&&
    !transcriptView?.hasActiveModel()&&waveRead.infos.every(info=>info.row===null&&matchesActiveEligibility(info));
  const waveFinished=()=>!!waveReceipt&&waveFresh()&&waveRead.infos.every(info=>info.row?.phase==="closed");
  function resetWaveSelection(){
    resetWaveFollow();waveSelection=[];waveRead=null;waveReceipt=null;waveExpected=null;waveUnknown=false;waveMessage="";waveRender=null;
  }
  async function readWaveTasks(next,ids){
    const selected=waveScope(next);if(!selected)throw Error();
    const batch=await bridge.readTeamWave(next,ids);
    const idle=!waveConflict(next)&&!next.runs.some(r=>r.phase!=="closed");
    if(idle)await readExecution(next,true);else loaded=await bridge.readTeamCatalog(next);
    const dependencyRows=new Map(batch.rows.map(item=>[item.taskId,item.execution]));
    const readDependency=async dep=>{
      if(!dependencyRows.has(dep))dependencyRows.set(dep,await bridge.readTeamExecution(next,dep));
      return dependencyRows.get(dep);
    };
    const infos=[];
    for(const item of batch.rows)infos.push(await taskEligibility(next,item.taskId,item.execution,true,readDependency));
    return {key:keyOf(selected),revision:next.revision,ids:[...ids],infos};
  }
  function verifyWaveRuns(read,receipt,expected){
    if(!receipt||receipt.status!=="admitted"||read.revision<receipt.revision||read.infos.length!==receipt.runs.length)return false;
    return read.infos.every((info,index)=>{
      const run=receipt.runs[index],row=info.row,profile=expected[index];
      return row&&row.taskId===run.taskId&&row.runId===run.runId&&row.profileId===profile.profileId&&
        row.profileRevision===profile.profileRevision&&row.model===profile.model;
    });
  }
  function waveContinuity(prior,actual){
    if(!prior)return true;
    if(prior.key!==actual.key||prior.revision>actual.revision||prior.infos.length!==actual.infos.length)return false;
    return prior.infos.every((info,i)=>info.taskId===actual.infos[i].taskId&&teamRunContinuity(info.row,actual.infos[i].row));
  }
  function waveOwnsRow(row){
    return !!row&&!!waveReceipt&&waveReceipt.status==="admitted"&&waveReceipt.runs.some(run=>run.taskId===row.taskId&&run.runId===row.runId);
  }
  function wavePollIdentity(){
    if(!snapshot||!waveReceipt||!waveExpected||!waveRead||waveUnknown||waveFollowStopped||waveObservationFailed||
      !waveAvailable()||!snapshot.capabilities.runtime||keyOf(waveScope(snapshot))!==waveKey||snapshot.revision<waveRead.revision||
      !matchingSelection(waveRead.ids)||!verifyWaveRuns(waveRead,waveReceipt,waveExpected)||
      waveRead.infos.every(info=>info.row?.phase==="closed"))return null;
    return JSON.stringify([waveKey,waveReceipt.runs.map((run,i)=>[run.taskId,run.runId,run.armRevision,
      waveExpected[i].profileId,waveExpected[i].profileRevision,waveExpected[i].model])]);
  }
  function updateWaveFollow(){
    const pin=wavePollIdentity();
    if(!pin){
      if(!snapshot&&waveReceipt&&waveRead&&!waveRead.infos.every(info=>info.row?.phase==="closed"))
        stopWaveFollow("批次实际快照未确认；已停止自动核对，请手动刷新。",true);
      else clearWaveTimer();
      return;
    }
    if(view!=="team"||document.hidden){stopWaveFollow("已暂停批次自动核对；返回后请手动刷新实际状态。");updateWave();return;}
    if(bridgeUncertain||actionUnknown||sessionUncertain()){
      stopWaveFollow("批次状态未确认；已停止自动核对。请手动读取，不重发请求。",true);updateWave();return;
    }
    if(bridgeBusy){clearWaveTimer();return;}
    if(waveFollowPin!==pin){waveFollowPin=pin;waveFollowCount=0;}
    if(waveFollowCount>=60){stopWaveFollow("批次自动核对已达上限；请手动刷新实际状态。");updateWave();return;}
    if(waveTimer!==null)return;
    waveTimer=setTimeout(()=>{
      waveTimer=null;
      if(wavePollIdentity()!==pin||view!=="team"||document.hidden||bridgeBusy||bridgeUncertain||actionUnknown)return;
      ++waveFollowCount;
      const before=snapshot,prior=waveRead,receipt=waveReceipt,expected=waveExpected,ids=[...waveSelection];
      void nativeOperation(async()=>{
        let latest=null,lastFailedRevision=null;
        try{
          for(let attempt=0;attempt<3;attempt++){
            latest=await bridge.snapshot();
            if(view!=="team"||document.hidden||waveFollowStopped||waveReceipt!==receipt||
              keyOf(waveScope(latest))!==prior.key||!matchingSelection(ids)||!latest.capabilities.runtime||
              latest.revision<before.revision||latest.revision<prior.revision||
              lastFailedRevision!==null&&latest.revision<=lastFailedRevision)throw Error();
            let batch,catalog;
            // Retry the read-only CAS only if the next observed global
            // revision actually advanced. Never repeat a send or cancel.
            try{batch=await bridge.readTeamWave(latest,ids);catalog=await bridge.readTeamCatalog(latest)}
            catch(error){
              if(error instanceof Error&&error.message==="invalid native team catalog")throw error;
              if(attempt===2)throw error;lastFailedRevision=latest.revision;continue;
            }
            const actual={key:prior.key,revision:latest.revision,ids,infos:batch.rows.map(item=>({key:prior.key,revision:latest.revision,
              taskId:item.taskId,row:item.execution,eligible:null,blocker:null}))};
            if(!verifyWaveRuns(actual,receipt,expected)||!waveContinuity(prior,actual)||
              view!=="team"||document.hidden||waveFollowStopped||waveReceipt!==receipt||!matchingSelection(ids))throw Error();
            const selected=actual.infos.find(info=>info.taskId===actionTask);
            if(selected&&actionRead?.row&&!teamRunContinuity(actionRead.row,selected.row))throw Error();
            loaded=catalog;waveRead=actual;waveObservationFailed=false;
            if(selected&&actionRead?.row){actionRead=selected;if(selected.row.phase==="closed")actionMessage="已核验实际运行结束状态。";}
            waveFollowMessage=actual.infos.every(info=>info.row.phase==="closed")?"本批全部实际终态已核验；可分别读取或审核。":"正在自动核对本批实际状态；不会自动重试。";
            return latest;
          }
          throw Error();
        }catch{
          actionRead=null;
          stopWaveFollow("批次自动核对未完成。请手动刷新实际状态；不会重发请求。",true);
          // Preserve exact historical row identity for a later explicit
          // check, but never display it as current after a failed observation.
          return latest&&keyOf(waveScope(latest))===prior.key&&latest.revision>=before.revision?latest:null;
        }
      });
    },2000);
  }
  function updateWave(){
    // A failed status read makes the snapshot unavailable, not a proof of
    // scope loss. Hide all rows but retain the exact batch identity for an
    // explicit readback after the same selected workspace is verified again.
    if(!snapshot){wavePanel.hidden=true;waveOptions.replaceChildren();waveResults.replaceChildren();waveRender=null;return;}
    const key=keyOf(waveScope(snapshot));
    if(key!==waveKey){waveKey=key;resetWaveSelection();}
    wavePanel.hidden=!key;
    if(!key){waveOptions.replaceChildren();waveResults.replaceChildren();return}
    const catalogFresh=fresh(),choiceLocked=bridgeBusy||!!waveReceipt||waveUnknown||actionLock()||durableBusy();
    const rows=waveFresh()?waveRead.infos:null;
    waveVerify.disabled=bridgeBusy||!waveSelection.length;
    waveVerify.textContent=waveReceipt||waveUnknown?"刷新这批实际状态":"读取并核验所选任务";
    waveSend.disabled=!waveReady();
    waveClear.disabled=bridgeBusy||!waveSelection.length||waveUnknown||!!waveReceipt&&!waveFinished();
    waveClear.textContent=waveReceipt?"清除已结束批次显示":"清除选择";
    waveStatus.textContent=waveUnknown?"批次操作结果未确认；只可读取核对，不自动重发，请重启应用后再执行变更。":
      actionUnknown?"原生执行状态未确认；仅可读取，不自动重发。":bridgeBusy?"等待原生状态…":
      waveObservationFailed?waveFollowMessage||"批次状态未核验，请手动刷新。":
      !catalogFresh?"请先读取原生团队目录。":!snapshot.capabilities.runtime?"模型服务尚未启用。":
      waveRead&&!rows?"批次状态已变更，请重新读取实际状态。":waveFollowMessage||waveMessage||(!waveSelection.length?"选择 1 至 6 项计划任务，系统不会自动核验或启动。":
        !rows?"已选择 "+waveSelection.length+" 项；请核验实际状态。":waveReady()?"所选任务条件均已核验，提交仍需原生确认。":"所选任务尚未全部核验就绪，或已有运行。");
    const signature=[loaded,waveSelection,waveRead,waveReceipt,waveUnknown,choiceLocked,rows,catalogFresh,bridgeBusy,providers,waveObservationFailed,waveFollowStopped];
    if(waveRender?.every((value,i)=>value===signature[i]))return;
    waveRender=signature;waveOptions.replaceChildren();waveResults.replaceChildren();
    for(const task of catalogFresh?loaded.tasks.filter(t=>t.kind==="planned-execution"):[]){
      const check=el("input"),label=el("label");check.type="checkbox";check.id="team-wave-select-"+task.id;
      check.checked=waveSelection.includes(task.id);check.disabled=choiceLocked||!check.checked&&waveSelection.length>=6;
      label.append(check,el("span",task.title+" · #"+task.id));waveOptions.append(label);
      check.onchange=()=>{
        if(choiceLocked||!catalogFresh||waveReceipt||waveUnknown)return;
        if(check.checked&&waveSelection.length<6&&!waveSelection.includes(task.id))waveSelection=[...waveSelection,task.id];
        else if(!check.checked)waveSelection=waveSelection.filter(id=>id!==task.id);
        resetWaveFollow();waveRead=null;waveMessage="";updateWave();$(check.id)?.focus();
      };
    }
    if(!waveOptions.children.length)waveOptions.append(el("p",catalogFresh?"暂无计划任务。":"尚未读取目录。","section-hint"));
    for(const id of waveSelection){
      const info=rows?.find(item=>item.taskId===id),row=info?.row,title=loaded?.tasks.find(task=>task.id===id)?.title??("任务 #"+id);
      const item=el("li",undefined,"catalog-row");const detail=el("div");
      const blockers={busy:"仍有未结束运行",setup:"执行配置未启用",unverified:"目录未核验",assignment:"缺少计划席位",model:"模型未连接","model-unverified":"模型未核验",binding:"席位模型绑定不匹配","human-dependency":"人工依赖未完成","planned-dependency":"计划依赖尚未审核接受"};
      const state=row?"运行 #"+row.runId+" · "+phaseLabels[row.phase]+(row.result?" · "+reviewLabels[row.result.review]:row.termination?" · "+terminationLabels[row.termination]:""):
        !info?"状态待核验":matchesActiveEligibility(info)?"条件已核验 · 尚无运行记录":blockers[info.blocker?.kind]??"当前模型或任务条件已变更";
      detail.append(el("strong",title+" · #"+id),el("p",state));
      if(row?.cancelRequested)detail.append(el("p","已请求取消；不代表远端停止。"));
      if(row?.result)detail.append(el("p","实际结果 #"+row.result.id+" · "+reviewLabels[row.result.review]));
      item.append(detail);
      if(row){
        const open=button("查看任务 / 取消或审核","team-wave-open-"+id,async()=>{
          await refreshTask(id);if(view==="team"&&!bridgeBusy&&actionTask===id)$("team-action-read-"+id)?.focus();
        });
        open.disabled=bridgeBusy;item.append(open);
      }
      waveResults.append(item);
    }
  }
  waveVerify.onclick=()=>{
    if(waveVerify.disabled||!waveAvailable())return;
    const ids=[...waveSelection],pin=waveKey;
    return nativeOperation(async()=>{
      const next=await bridge.snapshot();
      if(keyOf(waveScope(next))!==pin||!matchingSelection(ids))throw Error();
      const actual=await readWaveTasks(next,ids);
      if(waveReceipt&&waveExpected&&!verifyWaveRuns(actual,waveReceipt,waveExpected)||!waveContinuity(waveRead,actual)){
        stopWaveFollow("同一批次实际记录不一致；已停止自动核对。请手动读取。",true);throw Error();
      }
      const selected=actual.infos.find(info=>info.taskId===actionTask);
      if(selected&&actionRead?.row&&!teamRunContinuity(actionRead.row,selected.row))throw Error();
      resetWaveFollow();waveRead=actual;if(selected&&actionRead?.row)actionRead=selected;
      waveMessage=waveReceipt?"本批实际运行状态已核验；以各任务状态为准。":"所选任务的实际状态已读取。";
      return next;
    });
  };
  waveClear.onclick=()=>{if(waveClear.disabled)return;resetWaveSelection();updateWave();};
  waveSend.onclick=()=>{
    if(!waveReady()||waveSend.disabled)return;
    const before=snapshot,ids=[...waveSelection],pin=waveKey,known=waveRead,
      expected=known.infos.map(info=>({...info.eligible})),tasks=ids.map((taskId,i)=>({taskId,bindingRevision:expected[i].bindingRevision}));
    return nativeOperation(async()=>{
      try{
        const receipt=await bridge.sendTeamWave(before,tasks);
        if(receipt.status==="admitted"){waveReceipt=receipt;waveExpected=expected;}
        // Observe a possibly advancing actual batch. Never replay the send.
        let next=null,actual=null;
        for(let attempt=0;attempt<3;attempt++){
          next=await bridge.snapshot();if(keyOf(waveScope(next))!==pin||!matchingSelection(ids)||next.revision<receipt.revision)throw Error();
          try{actual=await readWaveTasks(next,ids);break}catch{if(attempt===2)throw Error();}
        }
        if(!actual)throw Error();
        if(receipt.status==="denied"){
          if(next.revision!==before.revision||actual.infos.some(info=>info.row!==null))throw Error();
          waveMessage="未批准本次批次操作；未启动所选任务。";
        }else{
          if(!verifyWaveRuns(actual,receipt,expected))throw Error();
          waveMessage="本批 "+ids.length+" 项任务的运行记录已核验。以实际状态为准，未自动安排依赖。";
        }
        resetWaveFollow();waveRead=actual;actionRead=null;resetFollow();return next;
      }catch{waveAdmissionUncertain=true;waveUnknown=true;actionUnknown=true;stopWaveFollow("批次操作结果未确认；不会自动重发。",true);waveRead=null;throw Error("team wave outcome unconfirmed")}
    },{mutation:true,label:"并发任务批次"});
  };
  // Prior-run recovery has to be outside the catalog panel: on restart the
  // actual catalog/runtime capability is disabled until explicit enablement.
  const priorPanel=$("team-prior-recovery"),priorRefresh=$("team-prior-refresh"),priorList=$("team-prior-list");
  const priorFresh=()=>priorTeam?.revision===snapshot?.revision&&keyOf(priorTeam)===keyOf(actionScope());
  function priorAvailable(){return actionAvailable()&&!snapshot.capabilities.runtime&&snapshot.runs.some(r=>r.workspaceId===actionScope().workspaceId&&r.workspaceEpoch===actionScope().workspaceEpoch&&r.phase!=="closed")}
  function updatePrior(){
    const key=keyOf(actionScope());
    if(priorScopeKey!==key){priorScopeKey=key;priorTeam=null;priorMessage="";}
    priorPanel.hidden=!priorAvailable()&&!(actionAvailable()&&priorFresh()&&priorMessage);
    priorRefresh.disabled=bridgeBusy;
    priorList.replaceChildren();
    if(priorPanel.hidden)return;
    $("team-prior-status").textContent=actionUnknown?"结果未确认；仅可读取，重启前不会再次提交。":priorFresh()?(priorMessage||"已读取实际上次会话的待处理记录。"):"请读取上次会话遗留的团队运行。";
    if(priorFresh())for(const row of priorTeam.candidates){
      const item=el("li",undefined,"catalog-row"),label=el("div");
      label.append(el("strong","任务 #"+row.taskId+" · 运行 #"+row.runId),el("p",phaseLabels[row.phase]+" · "+row.model));
      const close=button("确认关闭上次运行","team-prior-close-"+row.taskId,()=>closePrior(row));close.disabled=actionLock();item.append(label,close);priorList.append(item);
    }
    if(priorFresh()&&!priorTeam.candidates.length)priorList.append(el("li","没有已核验的团队遗留记录。"));
  }
  priorRefresh.onclick=()=>nativeOperation(async()=>{
    const next=await bridge.snapshot();priorTeam=null;priorMessage="";
    if(teamActionScope(next)&&!next.capabilities.runtime)priorTeam=await bridge.priorTeamCandidates(next);
    return next;
  });
  function closePrior(row){
    if(!priorFresh()||actionLock()||!priorAvailable())return;
    const before=snapshot,known=priorTeam;
    return nativeOperation(async()=>{
      try{
        const receipt=await bridge.reconcilePriorTeam(before,known,row.taskId),next=await bridge.snapshot();
        if(keyOf(teamActionScope(next))!==keyOf(teamActionScope(before))||next.revision!==receipt.revision||next.capabilities.runtime)throw Error();
        const actual=await bridge.readTeamExecution(next,row.taskId),prior=await bridge.priorTeamCandidates(next);
        if(receipt.status==="denied"){
          if(!sameOutcome(row,actual)||!prior.candidates.some(c=>sameOutcome(row,c)))throw Error();
        }else if(!exactRun(row,actual)||actual.phase!=="closed"||actual.result!==null||actual.termination!==receipt.termination||prior.candidates.some(c=>c.taskId===row.taskId))throw Error();
        priorTeam=prior;priorMessage=receipt.status==="denied"?"未批准关闭上次运行。":"已核验本地关闭："+terminationLabels[receipt.termination]+"。不会自动重发。";return next;
      }catch{actionUnknown=true;throw Error("prior task outcome unconfirmed")}
    },{mutation:true,label:"关闭上次团队运行"});
  }
  const names={"human":"人工成员","agent-seat":"计划智能体席位","human-manual":"人工任务","planned-execution":"计划执行任务","unassigned":"待分配","dependency-blocked":"等待依赖","ready-manual":"人工任务就绪","execution-prerequisites-met":"执行条件已满足（未启动）","manual-completed":"人工已完成","manual-in-progress":"人工进行中（本地记录）","manual-canceled":"人工已取消（依赖仍未满足）"};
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
    if(["start-human-task","cancel-human-task"].includes(type)){
      if(!manualEnabled()||item?.kind!== "human-manual")return;
      Object.assign(value,{taskId:item.id,expectedTaskRevision:item.modifiedRevision});
      try{teamEditPayload(value,loaded,true)}catch{return}
    }
    drafts.set(shownKey,{value,revision:loaded.revision,pending:false});update();
    (editor.querySelector("input,select,textarea")??$("catalog-save"))?.focus();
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
      const selectedRun=actionAvailable()&&actionTask===t.id&&actionFresh()?actionRead.row:null;
      const status=selectedRun?phaseLabels[selectedRun.phase]+(selectedRun.result?" · "+reviewLabels[selectedRun.result.review]:selectedRun.termination?" · "+terminationLabels[selectedRun.termination]:""):
        actionAvailable()&&t.kind==="planned-execution"&&t.status==="execution-prerequisites-met"?
          (actionTask===t.id&&actionFresh()?"尚无运行记录":"目录条件已满足 · 运行状态待核验"):names[t.status];
      content.append(el("strong",t.title+" · #"+t.id),el("p",names[t.kind]+" · "+status),el("p","负责人："+memberName(t.assignee)+(t.assignee?" · #"+t.assignee:"") ));
      if(t.description)content.append(el("p",t.description,"catalog-description"));
      if(t.dependencies.length)content.append(el("p","依赖："+t.dependencies.map(id=>taskName(id)+" · #"+id).join("、")));
      if(t.blockedBy.length)content.append(el("p","等待："+t.blockedBy.map(id=>taskName(id)+" · #"+id).join("、")));
      const actions=el("div",undefined,"catalog-actions");
      for(const [type,label] of [["edit-task","编辑任务"],["assign","分配成员"],["set-dependencies","调整依赖"]]){
        const b=button(label,"catalog-"+type+"-"+t.id,()=>begin(type,t));b.setAttribute("aria-label",label+" "+t.title+" · #"+t.id);b.disabled=!canEdit||!manualTaskMutable(t)||(actionFresh()&&actionRead.taskId===t.id&&actionRead.row!==null);actions.append(b);
      }
      if(manualEnabled()&&t.kind==="human-manual"&&t.manualCompletedRevision===null&&!Object.hasOwn(t,"manualCanceledRevision")){
        for(const [type,label] of [["start-human-task","记录人工开始"],["cancel-human-task","记录人工取消"]]){
          if(type==="start-human-task"&&t.status!=="ready-manual")continue;
          const b=button(label,"catalog-"+type+"-"+t.id,()=>begin(type,t));
          b.setAttribute("aria-label",label+" "+t.title+" · #"+t.id);b.disabled=!canEdit;actions.append(b);
        }
      }
      renderTaskActions(t,content,actions);
      row.append(content,actions);taskList.append(row);
    }
  }
  function renderEditor(){
    editor.replaceChildren();const d=draft();if(!d)return;
    const v=d.value,form=el("form",undefined,"catalog-form"),fields=el("fieldset");
    const action=v.type,heading={"create-member":"添加原生成员","edit-member":"编辑成员","create-task":"创建原生任务","edit-task":"编辑任务","assign":"分配成员","set-dependencies":"调整依赖","start-human-task":"记录人工任务已开始","cancel-human-task":"确认取消人工任务"}[action];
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
    const transition=["start-human-task","cancel-human-task"].includes(action);
    if(transition){const task=loaded?.tasks.find(t=>t.id===v.taskId);fields.append(el("p",(task?.title??"任务")+" · #"+v.taskId))}
    const message=el("p",undefined,"section-hint"),save=el("button",action==="start-human-task"?"确认开始":action==="cancel-human-task"?"确认取消":"保存原生目录","primary");save.type="submit";save.id="catalog-save";
    function valid(){try{if(locked())throw Error();teamEditPayload(v,loaded,manualEnabled());save.disabled=false;message.textContent=transition?
      "仅记录人工状态；不会调用模型、停止远端进程或标记任务完成，取消不会满足依赖。":"仅保存目录，不执行或审核任务。"}catch{save.disabled=true;message.textContent=locked()?"目录已变更或结果待确认，请核对后再编辑。":"请检查当前任务状态、必填字段、字节限制和依赖关系。"}}
    const cancel=button("取消编辑","catalog-cancel",()=>{if(d.pending||bridgeBusy)return;drafts.delete(shownKey);update();refresh.focus()});
    cancel.disabled=bridgeBusy||d.pending;
    fields.append(message,save);form.append(fields,cancel);editor.append(form);valid();
    form.onsubmit=e=>{
      e.preventDefault();if(save.disabled||locked()||d!==draft())return;
      const s=snapshot,old=loaded,key=shownKey;let operation;try{operation=teamEditPayload(v,old,manualEnabled())}catch{return}
      return nativeOperation(async()=>{
        d.pending=true;
        try{
          const receipt=await bridge.editTeamCatalog(s,old,operation);
          const next=await bridge.snapshot(),nextScope=teamCatalogScope(next);
          if(keyOf(nextScope)!==key||next.revision!==receipt.snapshot.revision||
            (next.capabilities.teamManualLifecycle===true)!==(s.capabilities.teamManualLifecycle===true))throw Error("team scope changed");
          const actual=await bridge.readTeamCatalog(next);
          if(JSON.stringify(actual)!==JSON.stringify(receipt.snapshot))throw Error("team receipt mismatch");
          loaded=actual;drafts.delete(key);return next;
        }catch{
          if(s.capabilities.teamSetup===true)teamMutationUnknown=true;
          throw Error("team outcome unconfirmed");
        }
      },{mutation:true,label:"保存团队目录"});
    };
  }
  function update(){
    updateSetup();updatePrior();
    const s=scope(),key=keyOf(s),active=view==="team",wasFocused=panel.contains(document.activeElement);
    if(wasFocused&&document.activeElement.id)focusId=document.activeElement.id;
    if(shownKey!==key){shownKey=key;loaded=null;rendered=null;renderedDraft=null;renderedLocked=null;bindings=null;bindingProviders=null;bindingRendered=null;memberChoice.value="";profileChoice.value="";actionTask=null;actionRead=null;renderedAction=null;resetFollow()}
    panel.hidden=!s;
    updateExecution();updateWave();updateWaveFollow();
    if(!s){board.replaceChildren();editor.replaceChildren();focusId=null;clearFollow();return}
    panel.setAttribute("aria-busy",String(bridgeBusy));
    const d=draft(),isFresh=fresh(),isLocked=locked();
    $("catalog-status").textContent=bridgeBusy?"等待原生服务…":d?.pending?"保存结果尚未确认。请读取目录并人工核对，不会自动重发。":setupUnknown||teamMutationUnknown||executionUnknown||actionUnknown||sessionUncertain()?"原生会话未确认，请核对后重启应用。":durableBusy()?"仍有未结束的原生任务，团队目录暂为只读。":!isFresh?"请读取当前原生工作区的团队目录。":d&&d.revision!==loaded.revision?"目录版本已变更，请取消旧编辑后重新选择。":"原生目录已核验 · 版本 "+loaded.revision;
    refresh.disabled=bridgeBusy;
    reconcile.hidden=!(d?.pending&&isFresh&&!bridgeBusy);
    const actionSignature=[actionTask,actionRead,actionUnknown,actionMessage,followMessage,actionFresh(),executionFresh(),bridgeBusy,bridgeUncertain,snapshot,providers];
    if(rendered!==loaded||renderedDraft!==d||renderedLocked!==isLocked||!renderedAction?.every((v,i)=>v===actionSignature[i])){
      renderBoard();renderEditor();rendered=loaded;renderedDraft=d;renderedLocked=isLocked;renderedAction=actionSignature;
    }
    if(active&&!bridgeBusy&&focusId&&(!document.activeElement||document.activeElement===document.body||panel.contains(document.activeElement))){const target=$(focusId);(target&&!target.matches(":disabled")&&!target.hidden?target:refresh).focus();focusId=null}
    else if(!active)focusId=null;
    updateFollow();
  }
  document.addEventListener?.("visibilitychange",()=>{updateFollow();updateWaveFollow()});
  refresh.onclick=()=>nativeOperation(async()=>{
    const next=await bridge.snapshot(),nextScope=teamCatalogScope(next);
    if(nextScope){const actual=await bridge.readTeamCatalog(next);loaded=actual;shownKey=keyOf(nextScope)}
    else loaded=null;
    return next;
  });
  reconcile.onclick=()=>{if(!draft()?.pending||!fresh()||bridgeBusy)return;drafts.delete(shownKey);update();refresh.focus();notify("已人工关闭待确认编辑，未重发。");};
  return {update,projectTaskCatalog:()=>fresh()?loaded:null,
    c5RuntimeSetup:()=>c5Mode()&&executionFresh()&&executionSetup.teamEnabled&&executionSetup.executionSetupEnabled&&!executionSetup.runtimeEnabled?executionSetup:null};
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
  if(commandPalette?.isOpen())return;
  if (event.key.toLowerCase() === "p" && event.shiftKey) {
    event.preventDefault();if(!event.repeat)commandPalette?.open();
  } else if (event.key.toLowerCase() === "k" && !event.shiftKey) {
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
  const append = $("preview-append"), draft = $("prompt");
  const hint = $("preview-hint"), defaultHint = hint.textContent;
  let appended = false;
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

  function showText(file, bytes, conversation) {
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
    if (/\.jsonl$/i.test(file.name) && !partial) {
      const session = piSessionPreview(text);
      if (session) {
        const select = el("select"), messages = el("div");
        select.setAttribute("aria-label", "pi 会话分支");
        session.leaves.forEach((id,index) => {
          const option = el("option", "分支 " + (index+1) + " · " + id);
          option.value = String(index);
          select.append(option);
        });
        select.selectedIndex = session.leaves.length - 1;
        select.onchange = () => {
          const rows = session.branch(session.leaves[select.selectedIndex]);
          messages.replaceChildren();
          for (const row of rows) messages.append(el("strong",row.label),el("pre",row.body));
          if (!rows.length) messages.append(el("p","本分支没有可显示的文本消息。"));
          info.textContent = "pi 会话 · " + session.leaves.length + " 个分支 · " + rows.length + " 条记录";
          body.scrollTop = 0;
        };
        hint.textContent = "只读查看消息、摘要和工具记录。不会执行工具、加载附件或发送内容。";
        body.replaceChildren(select,messages);
        select.onchange();
        return;
      }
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
    // Only offer complete UTF-8 source. Never copy a rendered fragment,
    // filesystem path, media bytes or the filename into a note.
    if (!partial && text.trim()) {
      const original = draft.value;
      const separator = original && !original.endsWith("\n") ? "\n" : "";
      const addition = separator + text.replace(/\r\n?/g, "\n");
      append.hidden = false;
      append.disabled = original.length + addition.length > draft.maxLength;
      if (append.disabled) hint.textContent = "追加后会超过本地笔记的 20,000 字符上限。未修改草稿。";
      append.onclick = () => {
        if (!dialog.open || selected !== file || append.disabled) return;
        if (view !== "chat" || state.active !== conversation || draft.value !== original) {
          append.disabled = true;
          hint.textContent = "当前对话或草稿已变更，请重新选择文件。";
          return;
        }
        draft.setRangeText(addition, original.length, original.length, "end");
        draft.dispatchEvent(new Event("input", {bubbles:true}));
        appended = true;
        dialog.close();
      };
    }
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
    const conversation = state.active;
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
      else showText(file, bytes, conversation);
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
    source.onclick = append.onclick = null;
    source.hidden = append.hidden = true;
    hint.textContent = defaultHint;
    $("preview-name").textContent = info.textContent = "";
    (appended ? draft : insertToggle).focus();
    appended = false;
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
  b.onclick = () => b.dataset.view==="native-chat"?openNativeChatPage():show(b.dataset.view);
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

const noteKey = $("note-save-key");
const noteKeyStorage = "pixh.local-note-save-key.v1";
function syncNoteKey() {
  const modified = noteKey.value === "modifier";
  const button = $("composer").querySelector('button[type="submit"]');
  $("prompt").title = noteKey.selectedOptions[0].textContent;
  button.title = modified ? "保存消息 (Ctrl / ⌘ + Enter)" : "保存消息 (Enter)";
  button.setAttribute("aria-keyshortcuts", (modified ? "" : "Enter ") + "Control+Enter Meta+Enter");
}
try {
  if (localStorage.getItem(noteKeyStorage) === "modifier") noteKey.value = "modifier";
} catch {
  $("note-key-status").textContent = "无法读取快捷键偏好，本次使用默认设置。";
}
syncNoteKey();
noteKey.onchange = () => {
  syncNoteKey();
  try {
    localStorage.setItem(noteKeyStorage, noteKey.value);
    $("note-key-status").textContent = "快捷键已保存到本机。";
  } catch {
    $("note-key-status").textContent = "无法保存快捷键，设置仅在当前页面生效。";
  }
};
$("prompt").addEventListener("keydown", (e) => {
  if (e.defaultPrevented || e.isComposing || e.altKey) return;
  if (e.key === "Enter" && (e.ctrlKey || e.metaKey || (noteKey.value === "enter" && !e.shiftKey))) {
    e.preventDefault();
    if (!e.repeat) $("composer").requestSubmit();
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
  const previousFilter = taskFilter;
  if (taskFilter !== "all" && taskFilter !== "todo") taskFilter = "all";
  if (commit(addTask(state, t.value, o.value))) {
    t.value = "";
    o.value = "";
    t.focus();
  } else {
    taskFilter = previousFilter;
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
function setupScrollBottom(list, button, threshold = 120) {
  const sync = () => {
    const distance = list.scrollHeight - list.scrollTop - list.clientHeight;
    button.hidden = !list.childElementCount || list.clientHeight <= 0 || distance <= threshold;
  };
  button.onclick = () => {
    list.scrollTop = list.scrollHeight;
    sync();
  };
  list.addEventListener("scroll", sync, { passive: true });
  window.addEventListener("resize", sync);
  if (typeof MutationObserver === "function") {
    new MutationObserver(sync).observe(list, { childList: true });
  }
  sync();
  return sync;
}
syncChatScrollBottom = setupScrollBottom($("messages"), $("chat-scroll-bottom"));
syncTranscriptScrollBottom = setupScrollBottom($("transcript-entries"), $("transcript-scroll-bottom"));
function setupProviderPresets() {
  const presets = {
    openai: { transport: "public-https", endpoint: "https://api.openai.com/v1/chat/completions", model: "gpt-4.1", mode: "bearer-required" },
    deepseek: { transport: "public-https", endpoint: "https://api.deepseek.com/v1/chat/completions", model: "deepseek-chat", mode: "bearer-required" },
    openrouter: { transport: "public-https", endpoint: "https://openrouter.ai/api/v1/chat/completions", model: "openai/gpt-4.1-mini", mode: "bearer-required" },
    ollama: { transport: "local-loopback-anonymous", endpoint: "http://127.0.0.1:11434/v1/chat/completions", model: "qwen2.5:7b", mode: "anonymous" },
    lmstudio: { transport: "local-loopback-anonymous", endpoint: "http://127.0.0.1:1234/v1/chat/completions", model: "local-model", mode: "anonymous" },
  };
  const buttons = [...document.querySelectorAll("[data-provider-preset]")];
  const sync = () => {
    const localVisible = !$("provider-transport-field").hidden;
    const disabled = $("provider-endpoint").disabled;
    for (const btn of buttons) {
      btn.hidden = btn.hasAttribute("data-local-preset") && !localVisible;
      btn.disabled = disabled || btn.hidden;
    }
  };
  for (const btn of buttons) {
    btn.onclick = () => {
      sync();
      if (btn.disabled || btn.hidden) return;
      const preset = presets[btn.dataset.providerPreset];
      if (!preset) return;
      const transportField = $("provider-transport-field");
      if (preset.transport === "local-loopback-anonymous" && transportField.hidden) return;
      // A new provider template is an explicit change of setup context.
      // Clear both transient credential drafts; do not reuse or persist them.
      $("provider-key").value = "";
      $("provider-activate-key").value = "";
      const transport = $("provider-transport");
      if (!transportField.hidden && transport.value !== preset.transport) {
        transport.value = preset.transport;
        transport.dispatchEvent(new Event("change"));
      }
      $("provider-endpoint").value = preset.endpoint;
      $("provider-endpoint").dispatchEvent(new Event("input"));
      $("provider-model").value = preset.model;
      if (preset.transport !== "local-loopback-anonymous") {
        const mode = $("provider-mode");
        mode.value = preset.mode;
        mode.dispatchEvent(new Event("change"));
      }
      const keyField = $("provider-key");
      (!keyField.hidden && !keyField.disabled ? keyField : $("provider-model")).focus();
      notify("已填入服务商模板，请核对地址与模型后再确认创建。");
    };
  }
  sync();
  return sync;
}
function setupPurgeTemplates() {
  const templates = {
    direct: "请直接给出结论、可执行步骤或代码，避免空泛铺垫；信息不足时明确列出缺失前提，不要臆造。",
    review: "请以严格代码审查视角回复：优先指出正确性缺陷、安全边界、并发/状态竞争与遗漏测试，并说明触发条件与最小修复方案。",
    debug: "请按根因排障流程回复：1) 列出最可能的根因假设；2) 给出最小复现与观测命令；3) 确认根因后再提供最小改动与验证步骤。",
    clear: "",
  };
  const buttons = [...document.querySelectorAll("[data-purge-template]")];
  const sync = () => {
    const disabled = $("purge-preset").disabled;
    for (const btn of buttons) btn.disabled = disabled;
  };
  if (typeof MutationObserver === "function") {
    new MutationObserver(sync).observe($("purge-preset"), { attributes: true, attributeFilter: ["disabled"] });
  }
  for (const btn of buttons) {
    btn.onclick = () => {
      sync();
      if (btn.disabled) return;
      const kind = btn.dataset.purgeTemplate;
      if (!Object.hasOwn(templates, kind)) return;
      const preset = $("purge-preset");
      preset.value = templates[kind];
      preset.dispatchEvent(new Event("input"));
      preset.focus();
      notify(kind === "clear" ? "已清空预设草稿，尚未保存。" : "已填入治理模板草稿，可先预览效果再保存。");
    };
  }
  sync();
  return sync;
}
function createPluginManagementView(){
  const card=$("plugin-management-card"),statePill=$("plugins-manager-state"),status=$("plugin-management-status"),
    refresh=$("plugin-management-refresh"),open=$("plugin-management-open"),close=$("plugin-management-close"),
    content=$("plugin-management-content"),trusted=$("plugin-trust-sources"),sourceChoice=$("plugin-offer-source"),
    importButton=$("plugin-offer-import"),installedList=$("plugin-installed-list"),offerList=$("plugin-offer-list"),reconcile=$("plugin-management-reconcile");
  let inventory=null,readback="unread",pending=null,message="",working=false,rendered=null;
  const available=()=>snapshot?.capabilities?.pluginManagement===true;
  const ready=()=>available()&&inventory?.status==="ready"&&readback==="verified";
  const locked=()=>working||bridgeBusy||bridgeUncertain||!!pending||!ready();
  const equality=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
  const labels={install:"原生确认安装",update:"核验并更新",disable:"原生确认禁用",reopen_inactive:"恢复为未激活",rollback:"原生确认回滚",remove:"原生确认移除"};
  const stateLabels={installed_inactive:"已安装 · 未激活",disabled:"已禁用"};
  function summary(row){
    const body=el("div");
    body.append(el("strong",row.plugin_id+" · v"+row.version),el("p",(row.kind==="core_wasm"?"WASM 核心包":"数据包")+" · "+(row.state===null?"本地签名候选":stateLabels[row.state])));
    body.append(el("p","来源 "+row.source_id+" · 签名者 "+row.signer_id),el("p","包 SHA-256："+row.pack_sha256),el("p","字节数："+row.pack_bytes));
    body.append(el("p","声明必需能力："+(row.required_capabilities.join("、")||"无")+"；可选能力："+(row.optional_capabilities.join("、")||"无")));
    return body;
  }
  function requestId(){
    const bytes=new Uint8Array(16);
    globalThis.crypto.getRandomValues(bytes);
    const id=[...bytes].map(value=>value.toString(16).padStart(2,"0")).join("");
    if(!bytes.some(value=>value!==0))throw Error("native request identity unavailable");
    return id;
  }
  function errorMessage(kind){
    return ({canceled:"已取消文件选择。请读取当前会话核对。",
      denied:"未批准原生操作。请读取实际目录核对，系统不会自动重试。",
      stale:"原生插件目录或审核已变更。请重新读取并人工核对，不自动重试。",
      unverified:"签名安装包或信任校验未通过。请读取目录核对，不会自动安装或执行。",
      recovery:"原生插件目录需要恢复；管理操作已锁定。",
      capacity:"已达原生管理容量限制。请读取目录核对。",
      busy:"原生插件管理繁忙。请读取目录核对。"})[kind]??"插件操作结果尚未确认。请读取实际目录核对，不会自动重试。";
  }
  function setInventory(actual){inventory=actual;readback="verified";rendered=null;}
  async function readSession(s){
    try{return {kind:"inventory",actual:await bridge.pluginInventory(s)}}
    catch(error){if(pluginErrorKind(error)==="not-open")return {kind:"closed"};throw error;}
  }
  function acceptRead(result){
    if(result.kind==="inventory"){setInventory(result.actual);}
    else{inventory=null;readback="closed";rendered=null;}
  }
  function update(){
    const cap=available();
    statePill.textContent=cap?"已提供原生管理入口":"当前版本未提供";
    statePill.setAttribute("data-state",cap?"readonly":"disabled");
    if(!cap){
      // Null snapshot is not proof of session closure. Do not expose
      // stale metadata, but retain the exact session for explicit readback.
      content.hidden=true;trusted.replaceChildren();installedList.replaceChildren();offerList.replaceChildren();rendered=null;
      if(snapshot){inventory=null;readback="unread";pending=null;message="";}
      else if(inventory||pending){readback="unknown";}
      open.disabled=refresh.disabled=close.disabled=true;return;
    }
    refresh.disabled=working||bridgeBusy;
    open.disabled=working||bridgeBusy||bridgeUncertain||!!pending||readback!=="closed";
    close.hidden=!inventory;close.disabled=working||bridgeBusy||!inventory||readback!=="verified";
    content.hidden=!inventory||readback!=="verified";
    importButton.disabled=locked()||!inventory?.trustedSources.some(row=>row.sourceId===sourceChoice.value);
    sourceChoice.disabled=locked();
    reconcile.hidden=!(pending&&(readback==="verified"&&inventory?.status==="ready"||readback==="closed"));
    reconcile.disabled=working||bridgeBusy;
    status.textContent=working?"等待原生选择、确认或目录核验…":
      readback==="unread"?message||"尚未读取原生插件会话。请明确读取，不会自动选择信任。":
      readback==="unknown"?message||"会话或变更尚未核验。仅可读取；不会自动重试。":
      readback==="closed"?message||"当前未开启信任会话。请明确选择信任描述文件。":
      inventory?.status==="needs_recovery"?"原生目录需要恢复或信任/签名校验未通过。无法安全管理；本界面不提供未经验证的恢复操作。请关闭会话并核对本机目录。":
      message||"签名插件目录已核验 · 版本 "+inventory.stamp.revision+"。管理不会激活或执行插件。";
    if(!inventory||readback!=="verified"){trusted.replaceChildren();installedList.replaceChildren();offerList.replaceChildren();rendered=null;return;}
    const signature=[inventory,locked(),working,bridgeBusy];
    if(rendered?.every((v,i)=>v===signature[i]))return;
    rendered=signature;
    trusted.replaceChildren();installedList.replaceChildren();offerList.replaceChildren();
    const prior=sourceChoice.value;sourceChoice.replaceChildren();
    for(const item of inventory.trustedSources){
      const row=el("li");row.append(el("strong",item.sourceId+" · "+item.signerId),el("p","签名公钥指纹 SHA-256："+item.signerKeySha256),
        el("p","本次批准的插件："+item.pluginIds.join("、")));trusted.append(row);
      const option=el("option",item.sourceId+" · "+item.signerId);option.value=item.sourceId;sourceChoice.append(option);
    }
    if(inventory.trustedSources.some(row=>row.sourceId===prior))sourceChoice.value=prior;
    importButton.disabled=locked()||!inventory.trustedSources.some(row=>row.sourceId===sourceChoice.value);
    function actionButton(action,id){
      const button=el("button",labels[action]);button.type="button";button.id="plugin-"+action+"-"+id;
      button.setAttribute("aria-label",labels[action]+" "+id);button.disabled=locked();
      button.onclick=()=>change(action,id);return button;
    }
    for(const row of inventory.installed){
      const item=el("li",undefined,"catalog-row"),body=summary(row),actions=el("div",undefined,"catalog-actions");
      const candidate=inventory.rollbackCandidates.find(value=>value.plugin_id===row.plugin_id);
      if(candidate)body.append(el("p","原生已核验保留版本 v"+candidate.version+" · "+candidate.pack_sha256));
      else body.append(el("p","无已核验保留回滚版本。","section-hint"));
      for(const action of ["update","disable","reopen_inactive","rollback","remove"]){
        try{pluginChangeSpec(inventory,action,row.plugin_id);actions.append(actionButton(action,row.plugin_id));}catch{}
      }
      item.append(body,actions);installedList.append(item);
    }
    if(!installedList.children.length)installedList.append(el("li",inventory.status==="ready"?"暂无已核验安装记录。":"当前安装记录不可核验。","section-hint"));
    for(const row of inventory.offers){
      const item=el("li",undefined,"catalog-row"),body=summary(row);item.append(body);
      try{pluginChangeSpec(inventory,"install",row.plugin_id);item.append(actionButton("install",row.plugin_id));}
      catch{body.append(el("p","已安装的同一插件请在安装记录中核验更新。","section-hint"));}
      offerList.append(item);
    }
    if(!offerList.children.length)offerList.append(el("li",inventory.status==="ready"?"暂无本次导入的签名候选。":"当前候选记录不可核验。","section-hint"));
  }
  function perform(work){
    if(!available()||working||bridgeBusy)return;
    const s=snapshot,focus=nativeActionFocus(card);working=true;message="";update();
    return nativeOperation(async()=>{
      try{await work(s)}
      catch(error){readback="unknown";message=errorMessage(pluginErrorKind(error));rendered=null;}
      return bridge.snapshot();
    },{label:"原生插件目录"}).finally(()=>{working=false;update();focus.finish(refresh)});
  }
  refresh.onclick=()=>perform(async s=>{
    const result=await readSession(s);acceptRead(result);
    message=result.kind==="closed"?"当前未开启信任会话。已安装包不由此会话自动移除。":
      pending?"已读取实际插件目录。请核对待确认操作，不会自动重发。":"已读取当前原生插件目录。";
  });
  open.onclick=()=>{
    if(open.disabled||readback!=="closed")return;
    return perform(async s=>{
      pending={kind:"open"};
      try{
        const actual=await bridge.openPluginManagement(s);
        setInventory(actual);pending=null;message="本次信任会话已建立。只管理已核验安装包，不执行插件。";
      }catch(error){
        if(["canceled","denied"].includes(pluginErrorKind(error))){
          const actual=await readSession(s);if(actual.kind!=="closed")throw Error();
          acceptRead(actual);pending=null;message="未批准或已取消信任选择；会话未开启。";
        }else throw error;
      }
    });
  };
  sourceChoice.onchange=update;
  importButton.onclick=()=>{
    if(importButton.disabled||locked())return;
    const known=inventory,source=sourceChoice.value;
    return perform(async s=>{
      pending={kind:"import"};
      try{
        setInventory(await bridge.importPluginOffer(s,known,source));pending=null;
        message="已核验本次本地签名候选目录；未安装、更新或执行插件。";
      }catch(error){
        if(["canceled","unverified"].includes(pluginErrorKind(error))){
          const actual=await readSession(s);
          if(actual.kind!=="inventory"||!equality(actual.actual,known))throw error;
          acceptRead(actual);pending=null;
          message=pluginErrorKind(error)==="canceled"?"已取消导入；候选和安装记录未变更。":"签名安装包未通过校验；候选和安装记录未变更。";
        }else throw error;
      }
    });
  };
  function change(action,id){
    if(locked())return;
    const known=inventory;let spec,request;
    try{spec=pluginChangeSpec(known,action,id);request=requestId()}catch{return}
    return perform(async s=>{
      pending={kind:"change",requestId:request,action,id};
      let receipt;
      try{receipt=await bridge.reviewPluginChange(s,known,action,id,request)}
      catch(error){
        if(pluginErrorKind(error)==="denied"){
          const actual=await readSession(s);if(actual.kind!=="inventory"||!equality(actual.actual,known))throw error;
          acceptRead(actual);pending=null;message="未批准本次插件变更，实际目录保持不变。";return;
        }
        throw error;
      }
      if(receipt.outcome==="unknown"){readback="unknown";message="插件变更结果未确认。仅可读取实际目录核对，不自动重发。";return;}
      const actual=await readSession(s);
      if(actual.kind!=="inventory"||!pluginApplyReadback(known,actual.actual,spec,receipt))throw Error();
      acceptRead(actual);pending=null;message=labels[action].replace("原生确认","")+" · "+id+" 已由实际目录核验；不执行插件。";
    });
  }
  close.onclick=()=>{
    if(close.disabled||!inventory)return;
    const known=inventory;
    return perform(async s=>{
      pending={kind:"close"};
      await bridge.closePluginManagement(s,known);
      const actual=await readSession(s);if(actual.kind!=="closed")throw Error();
      acceptRead(actual);pending=null;message="本次信任会话已关闭并核验；已安装包仍保留，不会自动执行。";
    });
  };
  reconcile.onclick=()=>{
    if(reconcile.hidden||reconcile.disabled)return;
    const focus=nativeActionFocus(card);pending=null;message="已人工核对当前目录并关闭待确认状态。没有重新发送操作。";update();focus.finish(refresh);
  };
  return {update};
}

/** Separate native ProjectInitial task owner. The renderer only selects
 * typed durable tasks; every approval, read and disclosure stays native. */
function createProjectTaskView(){
  const panel=$("project-task"),status=$("project-task-status"),choice=$("project-task-choice"),
    verify=$("project-task-verify"),linkRead=$("project-task-link-read"),send=$("project-task-send"),cancel=$("project-task-cancel"),
    grant=$("project-task-grant"),runChoice=$("project-task-run"),read=$("project-task-read"),
    cancelStatus=$("project-task-cancel-status"),observation=$("project-task-observation"),
    resultPanel=$("project-task-result"),resultBody=$("project-task-result-body"),reviewStatus=$("project-task-review-status"),accept=$("project-task-review-accept"),reject=$("project-task-review-reject");
  const labels={
    "queued-recorded":"已记录队列", "initial-armed-unsettled":"初次请求已记入待结算状态",
    "tool-request-recorded":"已记录模型请求本机工具", "local-read-admitted":"已记录本机读取准入",
    "local-result-recorded":"已记录本机结果（不代表已披露）", "disclosure-armed":"已记录披露待结算状态（不代表已发送成功）",
    "completed":"已记录最终完成", "closed-unknown":"本地运行已关闭；远端结果不确定"
  };
  let scopeKey=null,chosen="",setup=null,setupKey=null,link=null,knownReceipt=null,actualStatus=null,finalText=null,reviewPending=null,
    message="",cancelMessage="",sending=false,sendIssued=false,auxiliary=false,ownedBusy=false,
    pending=null,renderedTasks=null,renderedRuns=null,selectionPin=null;
  const cancelAttempts=new Set();
  let staleCancelProof=null;
  const key=s=>{const scope=projectTaskScope(s);return scope?JSON.stringify([scope.workspaceId,scope.workspaceEpoch]):null};
  const exactKey=s=>{const scope=projectTaskScope(s);return scope?JSON.stringify([scope.workspaceId,scope.workspaceEpoch,scope.expectedRevision]):null};
  const visible=()=>view==="team"&&snapshot?.capabilities?.projectTaskExecution===true&&c5Mode();
  const freshSetup=()=>setup!==null&&setupKey===exactKey(snapshot);
  const taskId=()=>pending?.taskId??chosen;
  const freshLink=()=>link&&link.taskId===taskId()&&key(snapshot)===JSON.stringify([link.workspaceId,link.workspaceEpoch])&&link.revision===snapshot?.revision;
  const cancelKey=(pin,id)=>JSON.stringify([pin,id]);
  const cancellable=()=>!!taskId()&&((sending&&sendIssued&&pending?.key===scopeKey)||
    (freshLink()&&link.run&&!["completed","closed-unknown"].includes(link.run.stage)&&!link.run.cancelObserved&&snapshot?.capabilities?.projectTaskMutationBlocked===true));
  const reviewReady=()=>visible()&&!ownedBusy&&!bridgeBusy&&!bridgeUncertain&&!c5Conflict()&&!c5TeamBlocked()&&
    !pending&&!reviewPending&&freshLink()&&link.run?.stage==="completed"&&link.run.review==="unreviewed"&&
    actualStatus?.runId===link.run.runId&&actualStatus.revision===link.revision&&finalText?.resultId===link.run.resultId&&finalText.revision===link.revision;
  const currentCatalog=()=>{
    const scope=projectTaskScope(snapshot),catalog=teamCatalogView?.projectTaskCatalog();
    return scope&&catalog?.workspaceId===scope.workspaceId&&catalog.workspaceEpoch===scope.workspaceEpoch&&catalog.revision===scope.expectedRevision?catalog:null;
  };
  const eligibleTasks=catalog=>catalog?.tasks.filter(task=>task.kind==="planned-execution"&&
    catalog.members.some(member=>member.kind==="agent-seat"&&member.id===task.assignee))??[];
  const selectedTask=()=>eligibleTasks(currentCatalog()).find(task=>task.id===chosen);
  const readableRuns=s=>{const scope=projectTaskScope(s);return scope?s.runs.filter(run=>run.workspaceId===scope.workspaceId&&run.workspaceEpoch===scope.workspaceEpoch):[]};
  const idle=()=>!ownedBusy&&!bridgeBusy&&!bridgeUncertain&&!c5Conflict()&&!c5TeamBlocked();
  const sendReady=()=>visible()&&!!scopeKey&&idle()&&freshSetup()&&setup.projectExecution&&setup.grantReady&&!!selectedTask()&&
    !pending&&!reviewPending&&freshLink()&&link.run===null&&!snapshot.runs.some(run=>run.phase!=="closed");
  function clearObservation(){actualStatus=null;finalText=null;}
  function clearScope(){
    setup=null;setupKey=null;link=null;chosen="";knownReceipt=null;clearObservation();
    message="";cancelMessage="";selectionPin=null;renderedTasks=null;renderedRuns=null;staleCancelProof=null;
  }
  function setOptions(select,items,placeholder,value,label){
    select.replaceChildren();
    const empty=el("option",placeholder);empty.value="";select.append(empty);
    for(const item of items){const option=el("option",label(item));option.value=item.id;select.append(option);}
    select.value=items.some(item=>item.id===value)?value:"";
  }
  function update(){
    const nextKey=key(snapshot);
    if(snapshot&&scopeKey!==nextKey){
      staleCancelProof=null;
      // Never relabel an in-flight receipt as a different workspace.
      if(pending||reviewPending){projectTaskOutcomeUncertain=true;if(reviewPending)reviewPending.text=null;message="项目任务范围已变更；原操作结果未确认，不自动重发。";}
      else clearScope();
      scopeKey=nextKey;
    }
    panel.hidden=!visible();
    if(panel.hidden){
      finalText=null;resultBody.textContent="";resultPanel.hidden=true;
      observation.replaceChildren();observation.hidden=true;return;
    }
    const catalog=currentCatalog(),tasks=eligibleTasks(catalog),runs=readableRuns(snapshot);
    if(renderedTasks!==catalog){
      renderedTasks=catalog;
      // A running task keeps its pinned identity, even after the catalog
      // revision advances; it never authorizes another task selection.
      const pinnedTask=pending?.taskId??reviewPending?.taskId??(link?.taskId===chosen?chosen:null);
      const options=pinnedTask&&selectionPin?.id===pinnedTask&&!tasks.some(t=>t.id===pinnedTask)?[...tasks,selectionPin]:tasks;
      setOptions(choice,options,"请选择已分配计划席位的任务",chosen,t=>t.title+" · #"+t.id);
      if(!pinnedTask&&!options.some(t=>t.id===chosen))chosen="";
    }
    if(renderedRuns!==snapshot){
      const previous=runChoice.value;renderedRuns=snapshot;
      setOptions(runChoice,runs,"请选择真实运行记录",knownReceipt?.runId??actualStatus?.runId??previous,r=>"运行 #"+r.id);
    }
    choice.disabled=ownedBusy||bridgeBusy||bridgeUncertain||!catalog||!!pending||!!reviewPending;
    const canRead=!!nextKey&&!auxiliary&&(!bridgeBusy||ownedBusy);
    verify.disabled=!canRead||sending||c5Conflict();
    linkRead.disabled=!canRead||!taskId();
    send.disabled=!sendReady();
    cancel.hidden=!sending&&!cancellable();
    cancel.disabled=!canRead||!cancellable()||cancelAttempts.has(cancelKey(scopeKey,taskId()));
    grant.disabled=ownedBusy||bridgeBusy||!projectScope(snapshot);
    runChoice.disabled=!canRead||!runs.length;
    read.disabled=!canRead;
    read.textContent=runChoice.value?"读取实际项目运行状态":"读取当前真实运行记录";
    status.textContent=sending?"等待实际原生确认及任务回执；不会重复提交。":
      c5Conflict()?"项目任务原生状态未确认。只读取核对，不重复发送。"+(message?" "+message:""):
      message||(!nextKey?"当前没有选定的原生工作区。":!freshSetup()?"请读取当前工作区的原生项目执行配置。":
        !setup.projectExecution?"当前原生执行条件未就绪；请先核验团队、模型服务及可执行模式。":
        !setup.grantReady?"尚未核验到有效项目授权；请在项目文件中明确授权后重新读取。":
        !catalog?"请先读取当前原生团队目录。":!selectedTask()?"请选择已分配原生计划席位的任务。":!freshLink()?"请核验所选任务的实际关联。":link.run?"已存在原生运行；只读取或审核，不重复提交。":
        "执行配置与项目授权已读取；原生仍会重新核验绑定、依赖和每次确认。");
    cancelStatus.textContent=cancelMessage;
    const fresh=actualStatus?.revision===snapshot?.revision&&exactKey(snapshot)===JSON.stringify([actualStatus.workspaceId,actualStatus.workspaceEpoch,actualStatus.revision]);
    observation.hidden=!fresh;
    observation.replaceChildren();
    if(fresh){
      observation.append(el("p","实际运行 #"+actualStatus.runId+" · "+labels[actualStatus.stage]));
      if(actualStatus.cancelObserved)observation.append(el("p","已观察到原生取消记录；不代表远端已停止。"));
      if(actualStatus.revocationObserved)observation.append(el("p","已观察到原生授权撤销记录。"));
      if(freshLink()&&link.run?.runId===actualStatus.runId)observation.append(el("p","实际关联：任务 #"+link.taskId));
    }
    resultPanel.hidden=!(fresh&&actualStatus.stage==="completed"&&finalText?.resultId===actualStatus.resultId&&finalText.revision===actualStatus.revision);
    resultBody.textContent=resultPanel.hidden?"":finalText.text;
    const associated=freshLink()&&link.run?.runId===actualStatus?.runId;
    reviewStatus.textContent=resultPanel.hidden?"":!associated?"请读取所选任务的真实关联后核验审核状态。":
      reviewPending?"审核结果未确认；只读取核对，不自动重发。":
      actualStatus.review==="accepted"?"实际结果已接受 · 审核 #"+actualStatus.reviewId:
      actualStatus.review==="rejected"?"实际结果已拒绝 · 审核 #"+actualStatus.reviewId:"实际结果尚未审核。接受或拒绝需要另行原生确认。";
    accept.hidden=reject.hidden=resultPanel.hidden||!associated||actualStatus?.review!=="unreviewed";
    accept.disabled=reject.disabled=!reviewReady();
  }
  function begin(){
    if(!ownedBusy&&bridgeBusy)return false;
    ownedBusy=true;bridgeBusy=true;renderNative();return true;
  }
  function finish(){
    if(!sending&&!auxiliary){ownedBusy=false;bridgeBusy=false;}
    renderNative();
  }
  function requireFresh(next,pin){
    if(key(next)!==pin||!projectTaskScope(next)||snapshot&&key(snapshot)===pin&&next.revision<snapshot.revision)throw Error();
    snapshot=next;return next;
  }
  async function readRun(next,runId,pin){
    const found=await bridge.readProjectTaskStatus(next,runId);
    let body=null;
    if(found.stage==="completed")body=await bridge.readProjectTaskResult(next,found);
    if(key(snapshot)!==pin||snapshot.revision!==next.revision)throw Error();
    actualStatus=found;finalText=view==="team"?body:null;
  }
  // Only a confirmed stale-no-request receipt can retire its local attempt.
  // Keep that proof across a failed observation, then require a fresh explicit
  // task-link readback. A null link is sufficient only for the exact still
  // pending pre-arm operation, never a previously bound run.
  function reconcileStaleCancel(next,actual,pin,id){
    const proof=staleCancelProof;
    if(!proof||proof.pin!==pin||proof.id!==id||next.revision<proof.minRevision||
      !next.capabilities.projectTaskMutationBlocked||key(snapshot)!==pin||snapshot.revision!==next.revision)return false;
    const pendingSame=sending&&sendIssued&&proof.pending!==null&&pending===proof.pending&&pending.key===pin&&pending.taskId===id;
    const sameBound=proof.runId!==null&&actual.run?.runId===proof.runId;
    if((proof.runId!==null&&!sameBound)||actual.run?.cancelObserved||["completed","closed-unknown"].includes(actual.run?.stage)){staleCancelProof=null;return false;}
    const active=actual.run&&!["completed","closed-unknown"].includes(actual.run.stage)&&!actual.run.cancelObserved;
    if(!(proof.runId!==null?sameBound&&active:pendingSame&&(actual.run===null||active)))return false;
    staleCancelProof=null;cancelAttempts.delete(cancelKey(pin,id));
    cancelMessage="本次未发出本地取消请求；已核验同一活动任务，可重新明确请求取消。不会自动重试。";
    return true;
  }
  async function observeLink(next,id,pin){
    const actual=await bridge.readProjectTaskLink(next,id);
    if(actual.run){
      await readRun(next,actual.run.runId,pin);
      if(JSON.stringify(actualStatus)!==JSON.stringify(actual.run))throw Error();
    }else{clearObservation();}
    link=actual;
    reconcileStaleCancel(next,actual,pin,id);
    // Exact authoritative binding, not a generic run ID guess. A null
    // after an uncertain send is not proof that no external request occurred.
    if(!sending&&pending?.taskId===id&&pending.key===pin&&actual.run&&
      ["completed","closed-unknown"].includes(actual.run.stage)&&!next.capabilities.projectTaskMutationBlocked){
      if(knownReceipt&&(knownReceipt.runId!==actual.run.runId||knownReceipt.status!==actual.run.stage||
        (actual.run.stage==="completed"&&knownReceipt.resultId!==actual.run.resultId)))throw Error();
      pending=null;projectTaskOutcomeUncertain=false;
      message="已核验所选任务的实际终态记录；不会重发原请求。";
    }
    if(reviewPending?.taskId===id&&reviewPending.key===pin&&actual.run?.runId===reviewPending.runId&&
      actual.run.resultId===reviewPending.resultId&&actual.run.review===reviewPending.review&&finalText?.text===reviewPending.text&&!next.capabilities.projectTaskMutationBlocked){
      reviewPending=null;projectTaskOutcomeUncertain=false;
      message="已核验所选任务的实际审核记录；未重发审核。";
    }
    return actual;
  }
  async function reconcileReceipt(receipt,before,pin){
    const next=requireFresh(await bridge.snapshot(),pin);
    if(["denied-before-admission","cancelled-before-admission"].includes(receipt.status)){
      if(next.revision!==before.revision||JSON.stringify(next.runs)!==JSON.stringify(before.runs))throw Error();
      if((await observeLink(next,pending.taskId,pin)).run!==null)throw Error();
      // This exact native denial + unchanged snapshot + null binding is
      // the sole proof that the next explicit submission is a new attempt.
      cancelAttempts.delete(cancelKey(pin,pending.taskId));
      staleCancelProof=null;
      message=receipt.status==="cancelled-before-admission"?"已核验在准入前取消；未记录本次项目任务运行，不会自动重发。":"未批准初次请求；未记录本次项目任务运行。";
      pending=null;knownReceipt=null;selectionPin=null;
      return;
    }
    if(next.revision<receipt.revision)throw Error();
    const verified=await observeLink(next,pending.taskId,pin);
    if(verified.run?.runId!==receipt.runId||actualStatus.stage!==receipt.status||receipt.status==="completed"&&actualStatus.resultId!==receipt.resultId)throw Error();
    pending=null;projectTaskOutcomeUncertain=next.capabilities.projectTaskMutationBlocked===true;
    message=actualStatus.stage==="completed"?"最终模型回复已由实际原生记录核验。":"本地运行已关闭；远端结果不确定，未生成虚构回复。";
  }
  choice.onchange=()=>{if(choice.disabled)return;chosen=choice.value;const selected=selectedTask();selectionPin=selected?{id:selected.id,title:selected.title}:null;setup=null;setupKey=null;link=null;message="";knownReceipt=null;clearObservation();update();};
  verify.onclick=async()=>{
    if(verify.disabled||!visible()||!scopeKey)return;
    const pin=scopeKey,focus=nativeActionFocus(panel);auxiliary=true;
    if(!begin()){auxiliary=false;focus.finish(verify);return;}setup=null;setupKey=null;message="";update();
    try{
      const next=requireFresh(await bridge.snapshot(),pin);
      setup=await bridge.projectTaskSetup(next);setupKey=exactKey(next);
      if(taskId())await observeLink(next,taskId(),pin);
    }catch{setup=null;setupKey=null;link=null;clearObservation();message="原生项目配置或所选任务未核验，请重新读取；不会自动提交任务。";}
    finally{auxiliary=false;finish();focus.finish(verify);}
  };
  grant.onclick=()=>{
    if(grant.disabled||!projectScope(snapshot))return;
    show("native-chat");$("project-files").open=true;$("project-files-summary").focus();
  };
  send.onclick=async()=>{
    if(send.disabled||!sendReady())return;
    const before=snapshot,pin=scopeKey,task=selectedTask(),focus=nativeActionFocus(panel);
    sending=true;sendIssued=false;pending={key:pin,taskId:task.id};selectionPin={id:task.id,title:task.title};knownReceipt=null;clearObservation();cancelMessage="";message="";
    if(!begin()){sending=false;pending=null;selectionPin=null;focus.finish(verify);return;}
    let invoked=false;
    try{
      const next=requireFresh(await bridge.snapshot(),pin);
      if(next.revision!==before.revision)throw Error();
      const latest=await bridge.projectTaskSetup(next),latestLink=await bridge.readProjectTaskLink(next,task.id);
      if(!latest.projectExecution||!latest.grantReady||latestLink.run!==null)throw Error();
      const operation=bridge.sendProjectTask(next,latest,task.id,latestLink);
      invoked=true;sendIssued=true;update();
      const receipt=await operation;
      knownReceipt=receipt;await reconcileReceipt(receipt,before,pin);
    }catch{
      if(invoked){projectTaskOutcomeUncertain=true;message="本次项目任务结果未确认。请读取真实运行；不会自动重发。";}
      else{pending=null;selectionPin=null;message="原生条件已变更或未核验；本次未提交任务。";}
    }finally{sending=false;sendIssued=false;setup=null;setupKey=null;finish();focus.finish(verify);}
  };
  cancel.onclick=async()=>{
    if(cancel.disabled||!cancellable()||auxiliary)return;
    const id=taskId(),pin=scopeKey,expected=pending,originalLink=freshLink()?link:null,focus=nativeActionFocus(panel);
    cancelAttempts.add(cancelKey(pin,id));staleCancelProof=null;auxiliary=true;
    if(!begin()){auxiliary=false;focus.finish(read);return;}
    cancelMessage="等待原生本地取消回执…";update();
    try{
      const next=requireFresh(await bridge.snapshot(),pin);
      if(sending){if(!sendIssued||pending!==expected)throw Error();}
      else{
        const bound=await bridge.readProjectTaskLink(next,id);
        if(!bound.run||bound.run.runId!==link?.run?.runId||["completed","closed-unknown"].includes(bound.run.stage)||
          bound.run.cancelObserved||!next.capabilities.projectTaskMutationBlocked)throw Error();
      }
      const receipt=await bridge.cancelProjectTask(next,id);
      if(receipt.status==="stale-no-request"){
        // The native active-task CAS proved that this cancellation signal
        // never ran. A later explicit user click is allowed only if this
        // exact same still-active task/owner is independently observed.
        cancelMessage="状态已变化，本次未发出本地取消请求。正在核对同一原生活动任务。";
        staleCancelProof={pin,id,minRevision:receipt.revision,runId:originalLink?.run?.runId??null,pending:expected};
        const observed=requireFresh(await bridge.snapshot(),pin);
        if(observed.revision<receipt.revision||!observed.capabilities.projectTaskMutationBlocked)throw Error();
        const actual=await bridge.readProjectTaskLink(observed,id);
        if(actual.run){await readRun(observed,actual.run.runId,pin);if(JSON.stringify(actualStatus)!==JSON.stringify(actual.run))throw Error();}
        if(!reconcileStaleCancel(observed,actual,pin,id))throw Error();
        link=actual;
      }else cancelMessage="原生已接收本地取消请求；不代表已持久记录或远端已停止。";
    }catch{cancelMessage=cancelMessage.startsWith("状态已变化，本次未发出")?"已确认本次未发出本地取消请求，但当前活动任务未核验；不会自动重复，请读取实际状态。":"本地取消未确认；不会自动重试。请核对实际运行状态。";}
    finally{auxiliary=false;finish();focus.finish(read);}
  };
  linkRead.onclick=async()=>{
    if(linkRead.disabled||!taskId()||!scopeKey||auxiliary)return;
    const pin=scopeKey,id=taskId(),focus=nativeActionFocus(panel);
    auxiliary=true;if(!begin()){auxiliary=false;focus.finish(linkRead);return;}
    clearObservation();message="";update();
    try{
      const next=requireFresh(await bridge.snapshot(),pin);
      const actual=await observeLink(next,id,pin);
      if(!message)message=actual.run?"所选任务与实际原生运行的关联已核验。":"所选任务无已记录项目绑定；不代表未知请求没有远端效果。";
    }catch{link=null;clearObservation();message="所选任务关联未核验，请读取实际状态；不会自动提交。";}
    finally{auxiliary=false;finish();focus.finish(linkRead);}
  };
  runChoice.onchange=update;
  read.onclick=async()=>{
    if(read.disabled||!scopeKey||auxiliary)return;
    const pin=scopeKey,runId=runChoice.value,focus=nativeActionFocus(panel);
    auxiliary=true;if(!begin()){auxiliary=false;focus.finish(read);return;}
    clearObservation();message="";update();
    try{
      const next=requireFresh(await bridge.snapshot(),pin);
      if(!runId){message="当前原生运行记录已读取；请选择真实记录逐项核对。";return;}
      await readRun(next,runId,pin);
      // Manual run selection is not task association; use separate link readback to reconcile.
      message="原生项目运行状态已读取。";
    }catch{clearObservation();message="运行未核验为当前范围内的原生项目任务，请读取实际记录核对。";}
    finally{auxiliary=false;finish();focus.finish(read);}
  };
  async function review(decision){
    if(!reviewReady()||auxiliary)return;
    const pin=scopeKey,before=snapshot,known=link,old=finalText,focus=nativeActionFocus(panel);
    auxiliary=true;if(!begin()){auxiliary=false;focus.finish(linkRead);return;}
    let invoked=false;
    try{
      const next=requireFresh(await bridge.snapshot(),pin);
      if(next.revision!==before.revision)throw Error();
      const fresh=await bridge.readProjectTaskLink(next,known.taskId);
      if(JSON.stringify(fresh)!==JSON.stringify(known))throw Error();
      const operation=bridge.reviewProjectTaskResult(next,fresh,decision);
      invoked=true;reviewPending={key:pin,taskId:known.taskId,runId:known.run.runId,resultId:known.run.resultId,review:decision==="accept"?"accepted":"rejected",text:old.text};
      const receipt=await operation;
      const after=requireFresh(await bridge.snapshot(),pin);
      if(after.revision!==receipt.revision)throw Error();
      // Do not let generic reconciliation clear a mismatched explicit receipt.
      const observed=await bridge.readProjectTaskLink(after,known.taskId);
      if(observed.run?.runId!==known.run.runId||observed.run.resultId!==known.run.resultId||observed.run.review!==receipt.review||
        observed.run.reviewId!==receipt.reviewId)throw Error();
      await readRun(after,observed.run.runId,pin);
      if(JSON.stringify(actualStatus)!==JSON.stringify(observed.run)||finalText?.text!==old.text)throw Error();
      link=observed;reviewPending=null;projectTaskOutcomeUncertain=false;
      message=receipt.status==="denied"?"未批准本次审核；实际结果保持未审核。":receipt.review==="accepted"?"已核验实际结果接受记录。":"已核验实际结果拒绝记录。";
    }catch{
      if(invoked){projectTaskOutcomeUncertain=true;message="审核结果未确认。只读取所选任务实际关联以核对，不自动重发。";}
      else message="原生结果已变更或未核验；本次未提交审核。";
    }finally{auxiliary=false;finish();focus.finish(linkRead);}
  }
  accept.onclick=()=>review("accept");reject.onclick=()=>review("reject");
  return {update};
}

/** One explicitly reviewed native language-service owner. No automatic
 * session creation, path/command inputs, document bytes or model calls. */
function createNativeLspView(){
  const panel=$("native-lsp-card"),status=$("native-lsp-status"),read=$("native-lsp-read"),start=$("native-lsp-start"),
    choose=$("native-lsp-document"),stop=$("native-lsp-stop"),documentStatus=$("native-lsp-document-status"),
    form=$("native-lsp-hover-form"),line=$("native-lsp-line"),character=$("native-lsp-character"),
    hover=$("native-lsp-hover"),resultPanel=$("native-lsp-hover-result"),resultText=$("native-lsp-hover-text");
  const phases={idle:"当前原生未开启会话",unknown:"原生会话或清理状态不确定；请重启后核对",
    selecting:"原生正在选择或确认进程",active:"原生进程已核验；尚未打开文档",document_review:"原生正在选择或确认文档",
    document_ready:"原生文档会话已核验",querying:"原生正在读取悬停信息",stopping:"原生正在停止会话"};
  let known=null,origin=null,result=null,message="",uncertain=false,operation=null,auxiliary=false,ownedBusy=false,stopping=false,epoch=0,stopAttempt=null;
  const cap=s=>s?.capabilities?.nativeLsp===true;
  const visible=()=>cap(snapshot)&&view==="settings"&&!panel.hidden;
  const scopeKey=s=>{const scope=nativeLspScope(s);return scope?JSON.stringify([scope.workspaceId,scope.workspaceEpoch,scope.expectedRevision]):null};
  const workspaceKey=s=>{const scope=nativeLspScope(s);return scope?JSON.stringify([scope.workspaceId,scope.workspaceEpoch]):null};
  const current=()=>!!known&&cap(snapshot)&&cap(origin)&&scopeKey(snapshot)===scopeKey(origin);
  const sessionKey=known=>known?.sessionId?JSON.stringify([known.sessionId,known.workspaceId,known.workspaceEpoch,known.revision]):null;
  const canStop=()=>!!known?.sessionId&&cap(snapshot)&&workspaceKey(snapshot)===workspaceKey(origin)&&
    known.phase!=="stopping"&&stopAttempt!==sessionKey(known);
  const ordinaryIdle=()=>!ownedBusy&&!bridgeBusy&&!bridgeUncertain&&!c5Conflict()&&!waveConflict();
  const pos=input=>{if(!/^(0|[1-9][0-9]{0,9})$/.test(input.value))return null;const n=Number(input.value);return Number.isInteger(n)&&n<=2147483647?n:null;};
  function setKnown(value,s){
    if(sessionKey(value)!==sessionKey(known)||value.document!==known?.document||value.phase!=="document_ready")result=null;
    known=value;origin=s;uncertain=value.phase==="unknown";
  }
  function update(){
    if(!visible()||!current()||known?.phase!=="document_ready")result=null;
    const available=visible(),same=current(),phase=same?known.phase:null,canRead=available&&!auxiliary&&(!bridgeBusy||ownedBusy);
    read.disabled=!canRead;
    start.disabled=!available||!ordinaryIdle()||uncertain||!same||phase!=="idle"||!nativeLspScope(snapshot);
    choose.hidden=phase!=="active";choose.disabled=choose.hidden||!ordinaryIdle()||uncertain;
    stop.hidden=!canStop()&&!stopping;stop.disabled=!canRead||!canStop()||stopping;
    documentStatus.hidden=!same||!known?.document;
    documentStatus.textContent=documentStatus.hidden?"":"已核验相对文档："+known.document;
    form.hidden=phase!=="document_ready"||!known?.document||!known.hoverSupported;
    line.disabled=character.disabled=!ordinaryIdle()||uncertain||form.hidden;
    hover.disabled=line.disabled||pos(line)===null||pos(character)===null;
    resultPanel.hidden=!result||!same||result.text===null;
    resultText.textContent=resultPanel.hidden?"":result.text;
    status.textContent=stopping?"等待实际原生停止与清理回执…":operation?
      (same?phases[phase]+"。 ":"")+"等待原生操作回执；不会自动重发。":
      !cap(snapshot)?"当前版本或会话未提供原生语言服务。":
      uncertain?message||"操作状态未确认。只读取核对，不自动重试、重新启动或选择其他文档。":
      message||(!same?"请读取当前原生语言服务状态。":phases[phase]+(phase==="document_ready"&&!known.hoverSupported?"；未确认可用的悬停能力。":"。"));
    status.setAttribute("aria-label",status.textContent);
  }
  function begin(){
    if(!ownedBusy&&bridgeBusy)return false;
    ownedBusy=true;bridgeBusy=true;renderNative();return true;
  }
  function finish(){
    if(!operation&&!auxiliary&&!stopping){ownedBusy=false;bridgeBusy=false;}
    renderNative();
  }
  function requireSnapshot(next,pin,wholeRevision=true){
    if(!cap(next)||(wholeRevision?scopeKey(next)!==pin:workspaceKey(next)!==pin))throw Error();
    if(snapshot&&workspaceKey(next)===workspaceKey(snapshot)&&next.revision<snapshot.revision)throw Error();
    snapshot=next;return next;
  }
  async function readBack(s,expected=null){
    const actual=await bridge.nativeLspStatus(s);
    if(expected&&JSON.stringify(actual)!==JSON.stringify(expected))throw Error();
    return actual;
  }
  read.onclick=async()=>{
    if(read.disabled||!visible()||auxiliary)return;
    const pin=workspaceKey(snapshot),focus=nativeActionFocus(panel),observingEpoch=epoch,observingOperation=operation;
    auxiliary=true;if(!begin()){auxiliary=false;focus.finish(read);return;}
    try{
      const next=requireSnapshot(await bridge.snapshot(),pin,false);
      const actual=await readBack(next);
      if(observingEpoch!==epoch||stopping||observingOperation!==operation)return;
      setKnown(actual,next);message=actual.phase==="unknown"?"原生清理或会话状态不确定；不能继续原生操作，请重启核对。":
        phases[actual.phase]+"。只依据实际状态，不自动执行。";
    }catch{if(observingEpoch===epoch&&!stopping&&observingOperation===operation){uncertain=true;result=null;message="语言服务状态未核验；仅可重新读取状态，不自动启动或重试。";}}
    finally{auxiliary=false;finish();focus.finish(read);}
  };
  function errorHint(error){
    const reason=typeof error==="string"?error:error instanceof Error?error.message:"";
    return reason==="native LSP approval denied"?"未批准原生语言服务操作。":reason==="native LSP cancelled"?"原生操作已取消。":
      reason==="native LSP scope changed"?"原生会话范围或文件已变更。":reason==="native LSP selection refused"?"原生文件或根目录选择未通过校验。":
      reason==="native LSP executable unsupported"?"原生可执行文件不受支持。":"原生语言服务操作结果未确认。";
  }
  async function operate(kind,position){
    if(!visible()||!ordinaryIdle()||uncertain||!current())return;
    const before=snapshot,previous=known,pin=scopeKey(before),token=++epoch,focus=nativeActionFocus(panel);
    operation={kind,token};result=null;message="";
    if(!begin()){operation=null;focus.finish(read);return;}
    try{
      const next=requireSnapshot(await bridge.snapshot(),pin);
      const actual=await readBack(next,previous);
      if(token!==epoch)return;
      let receipt;
      if(kind==="start")receipt=await bridge.startNativeLsp(next,actual);
      else if(kind==="document")receipt=await bridge.chooseNativeLspDocument(next,actual);
      else receipt=await bridge.queryNativeLspHover(next,actual,position.line,position.character);
      if(token!==epoch)return;
      const after=requireSnapshot(await bridge.snapshot(),pin);
      const verified=await readBack(after,kind==="hover"?actual:receipt);
      if(token!==epoch)return;
      setKnown(verified,after);
      if(kind==="hover"&&view==="settings"&&!panel.hidden)result=receipt;
      message=kind==="start"?"实际语言服务会话已核验。独立文档选择仍需原生确认。":
        kind==="document"?"已核验原生打开的选定文档。不会自动查询。":
        receipt.text===null?"实际语言服务未返回悬停信息。":"已核验该位置的实际悬停结果（纯文本）。";
    }catch(error){
      if(token===epoch){uncertain=true;result=null;message=errorHint(error)+" 请读取实际会话状态核对，不自动重试。";}
    }finally{
      if(operation?.token===token)operation=null;
      finish();focus.finish(read);
    }
  }
  start.onclick=()=>{if(!start.disabled)return operate("start")};
  choose.onclick=()=>{if(!choose.disabled)return operate("document")};
  line.oninput=character.oninput=()=>{result=null;update()};
  form.onsubmit=e=>{e.preventDefault();if(!hover.disabled)return operate("hover",{line:pos(line),character:pos(character)});};
  stop.onclick=async()=>{
    if(stop.disabled||!canStop())return;
    const prior=known,priorOrigin=origin,pin=workspaceKey(snapshot),focus=nativeActionFocus(panel);
    stopAttempt=sessionKey(prior);++epoch;stopping=true;auxiliary=true;result=null;
    if(!begin()){stopping=false;auxiliary=false;focus.finish(read);return;}
    try{
      const next=requireSnapshot(await bridge.snapshot(),pin,false);
      await bridge.stopNativeLsp(next,priorOrigin,prior);
      const after=requireSnapshot(await bridge.snapshot(),pin,false),actual=await readBack(after);
      if(actual.phase!=="idle")throw Error();
      setKnown(actual,after);operation=null;message="原生已确认停止原会话并完成清理。";
    }catch{uncertain=true;message="原生停止或清理回执未确认。仅可读取状态核对，不自动重复停止或重启。";}
    finally{stopping=false;auxiliary=false;finish();focus.finish(read);}
  };
  return {update};
}

function createModelDiscoveryView(){
  const panel=$("model-discovery"),form=$("model-discovery-form"),input=$("model-discovery-destination"),
    submit=$("model-discovery-submit"),status=$("model-discovery-status"),list=$("model-discovery-results");
  let bound=null,result=null,message="",requesting=false,uncertain=false,rendered=null;
  const active=(s,p)=>s?.capabilities?.modelDiscovery===true&&s.capabilities.runtime===true&&activeModelProfile(p)?.mode==="anonymous"?activeModelProfile(p):null;
  const key=(s,p)=>{const profile=active(s,p);return profile?JSON.stringify([s.revision,p.catalogRevision,profile.id,profile.revision,profile.model,profile.transport]):null};
  const busy=()=>waveConflict()||c5ProfileBlocked()||bridgeBusy||bridgeUncertain||!!transcriptView?.hasActiveModel()||snapshot?.runs.some(r=>["dispatch-uncertain","running","stopping"].includes(r.phase));
  const current=()=>view==="settings"&&snapshot?.capabilities?.modelDiscovery===true?key(snapshot,providers):null;
  function update(){
    const cap=snapshot?.capabilities?.modelDiscovery===true;
    const next=current();
    if(next!==bound){bound=next;input.value="";result=null;message="";uncertain=false;rendered=null;}
    panel.hidden=!cap||c5ProfileBlocked();
    form.hidden=!next||c5ProfileBlocked();
    const profile=active(snapshot,providers);
    input.disabled=!next||busy()||requesting||uncertain;
    submit.disabled=input.disabled||uncertain||!profile||input.value.length>2048||!!providerInputIssue(input.value,profile.model,"anonymous",null,profile.transport);
    input.placeholder=profile?.transport==="local-loopback-anonymous"?"http://127.0.0.1:端口/模型列表路径":"https://服务商域名/模型列表路径";
    status.textContent=!next?"需连接匿名服务商；当前不支持带密钥的模型列表请求。":requesting?"等待原生确认及读取结果…":message||"请输入服务商的完整模型列表地址。";
    list.hidden=!result?.length;
    if(rendered!==result){rendered=result;list.replaceChildren();for(const model of result??[])list.append(el("li",model));}
  }
  input.oninput=()=>{result=null;message="";update()};
  form.onsubmit=e=>{
    e.preventDefault();
    update();if(submit.disabled||form.hidden||!bound)return;
    const s=snapshot,p=providers,pin=bound,destination=input.value;
    const scopeOf=value=>JSON.stringify([value?.selectedWorkspaceId??null,value?.workspaces.find(w=>w.id===value.selectedWorkspaceId)?.workspaceEpoch??null]);
    const scopePin=scopeOf(s),focus=nativeActionFocus($("provider-card"));
    input.value="";result=null;message="";requesting=true;update();
    return nativeOperation(async()=>{
      let receipt=null;
      try{receipt=await bridge.discoverProviderModels(s,p,destination)}
      catch{uncertain=true;notify("模型列表结果未确认，不自动重试。请读取配置核对。")}
      const actual=await bridge.snapshot(),metadata=await readProviders(actual);
      if(view!=="settings"||bound!==pin||key(actual,metadata)!==pin){result=null;return actual;}
      if(!receipt){message="查询结果未确认；不会自动重试。请重新读取配置或切换页面后再明确请求。";return actual;}
      if(receipt.status==="listed"){result=receipt.modelIds;message="已读取 "+result.length+" 个模型 ID；未更改当前模型配置。"}
      else if(receipt.status==="denied")message="未批准读取；未发送模型列表请求。";
      else message="服务商不支持或未返回可用模型列表（HTTP "+receipt.httpStatus+"）。";
      return actual;
    },{label:"读取模型列表",afterSuccess:()=>{requesting=false;update()}}).finally(()=>{
      requesting=false;update();
      focus.finish(current()===pin&&!input.disabled?input:$("provider-refresh"),
        snapshot?.capabilities?.modelDiscovery===true&&scopeOf(snapshot)===scopePin);
    });
  };
  return {update};
}

function setupModeStrip() {
  const strip = $("mode-strip");
  if (!strip) return () => {};
  const tabs = [...strip.querySelectorAll("[data-mode-target]")];
  const sync = () => {
    const caps = snapshot?.capabilities ?? null;
    const online = Boolean(bridge && caps);
    const badgeState = {
      chat: caps?.modelSetup === true
        ? { text: "本地笔记", state: "local" }
        : { text: "本地模式", state: "local" },
      "native-chat": !online
        ? { text: "需桌面端", state: "offline" }
        : projectAccessMode(snapshot)==="owned-area"
          ? { text: "私有项目只读", state: "readonly" }
          : projectAccessMode(snapshot)==="text"
            ? { text: "受控只读项目", state: "readonly" }
            : projectAccessMode(snapshot)==="metadata"
            ? { text: "仅目录信息", state: "readonly" }
            : caps.transcript === true
              ? { text: "原生对话", state: "ready" }
              : { text: "未启用", state: "disabled" },
      team: !online
        ? { text: "本地看板", state: "local" }
        : caps.teamExecutionActions === true && caps.runtime === true && caps.teamCatalog === true
          ? { text: "团队执行", state: "ready" }
          : caps.teamCatalog === true
            ? { text: "团队目录", state: "ready" }
            : caps.teams === true
              ? { text: "任务队列", state: "readonly" }
              : { text: "未启用", state: "disabled" },
      settings: !online
        ? { text: "本地设置", state: "local" }
        : caps.runtime === true
          ? { text: "模型已启用", state: "ready" }
          : caps.modelSetup === true
            ? { text: "模型未启用", state: "disabled" }
            : { text: "基础设置", state: "local" },
    };
    for (const tab of tabs) {
      const target = tab.dataset.modeTarget;
      const selected = view === target;
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
      const badge = tab.querySelector("[data-mode-badge]");
      const info = badgeState[target];
      if (badge && info) {
        badge.textContent = info.text;
        badge.setAttribute("data-state", info.state);
      }
    }
  };
  for (const tab of tabs) {
    tab.onclick = () => {
      const target = tab.dataset.modeTarget;
      if (target === "native-chat") {
        openNativeChatPage();
        const projectFiles = $("project-files");
        if (projectScope(snapshot) && projectFiles && !projectFiles.hidden) {
          projectFiles.open = true;
        }
      } else if (target) {
        show(target);
      }
    };
    tab.onkeydown = (e) => {
      if (e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
      const idx = tabs.indexOf(tab);
      let nextIdx = -1;
      if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
      else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
      else if (e.key === "Home") nextIdx = 0;
      else if (e.key === "End") nextIdx = tabs.length - 1;
      if (nextIdx >= 0) {
        e.preventDefault();
        tabs[nextIdx].focus();
      }
    };
  }
  sync();
  return sync;
}
function setupSettingsCategories() {
  const bar = $("settings-tabs");
  const panel = $("settings");
  const capList = $("capability-status-list");
  const emptyHint = $("settings-filter-empty");
  const nativeNav=$("native-feature-nav-list");
  let lastNativeNav=null;
  if (!bar || !panel) return () => {};
  const pills = [...bar.querySelectorAll("[data-settings-filter]")];
  const cards = [...panel.querySelectorAll("[data-settings-group]")];
  let activeFilter = "all";

  // A build may support an operation without it being enabled, authorised,
  // configured, or currently available to execute. Never conflate these.
  const capabilityItems = [
    ["modelSetup", "模型配置管理", "支持"],
    ["piSession", "本机 pi 会话", "支持 · 需私密链接"],
    ["runtime", "模型运行时", "已启用"],
    ["modelDisconnect", "会话断开与密钥清理", "支持"],
    ["modelLocalTransport", "本机回环 HTTP（匿名）", "支持"],
    ["modelListing", "新配置模型查询（可用一次性密钥）", "支持 · 需确认"],
    ["modelDiscovery", "匿名服务商模型列表（原生确认）", "支持 · 需确认"],
    ["transcript", "原生对话记录", "支持"],
    ["workspaces", "原生工作区管理", "支持"],
    ["projectReadOnly", "受控只读项目浏览", "支持 · 需授权"],
    ["projectOwnedArea", "限定已有私有项目目录", "限定范围 · 需授权"],
    ["projectMetadata", "项目目录信息（不读取内容）", "支持 · 需授权"],
    ["teams", "原生任务队列", "支持"],
    ["teamCatalog", "原生团队目录", "已启用"],
    ["teamExecutionActions", "团队执行动作", "支持 · 需配置"],
    ["teamExecutionWave", "显式并发任务批次（最多 6 项）", "支持 · 需确认"],
    ["pluginManagement", "原生签名插件管理（不执行）", "支持 · 需信任"],
    ["nativeLsp", "本机受信语言服务（原生确认）", "支持 · 需确认"],
    ["storageCompatibleV7ProjectInitial", "专用项目任务存储模式", "已打开"],
    ["storageCompatibleV7Team", "兼容团队存储模式", "已打开"],
    ["projectTaskExecution", "受控项目任务（独立原生确认）", "支持 · 需配置与授权"],
  ];
  function nativeRoutes(){
    const s=bridge?snapshot:null,c=s?.capabilities;if(!c)return [];
    const routes=[],add=(id,title,hint,go)=>routes.push({id,title,hint,go});
    const focus=id=>{const target=$(id);if(target&&!target.disabled&&target.getClientRects().length)target.focus();else $("main").focus();};
    const provider=()=>{applyFilter("providers");focus("provider-refresh")};
    if(c.modelSetup===true)add("models","模型配置",c.runtime===true?"运行时已启用；连接和发送仍需独立核验。":"需原生确认启用模型服务。",provider);
    if(c.modelDiscovery===true&&!c5ProfileBlocked(s))add("discovery","模型列表","仅已连接的匿名服务商；需要明确完整地址并原生确认。",()=>{
      applyFilter("providers");
      const input=$("model-discovery-destination");
      focus(input&&!input.disabled&&input.getClientRects().length?"model-discovery-destination":"provider-refresh");
    });
    if(c.transcript===true)add("chat","原生工作区对话","仅当前选定工作区的真实记录。",()=>{
      show("native-chat");focus("transcript-refresh");
    });
    const mode=projectAccessMode(s);
    if(mode)add("project",mode==="owned-area"?"已有私有项目文件夹":mode==="metadata"?"项目目录信息":"受控只读项目",
      mode==="metadata"?"仅名称、类型及大小；不读取内容。":mode==="owned-area"?"仅已有应用私有项目直接子文件夹；需原生授权。":"需原生选择文件夹并授权；不会自动读取或上传。",
      ()=>{
        if(projectScope(snapshot)){show("native-chat");$("project-files").open=true;focus("project-files-summary")}
        else{show("team");focus(snapshot?.workspaces?.length?"native-workspace-choice":"native-workspace-title")}
      });
    if(c.teamSetup===true||c.teamCatalog===true||c.teams===true)add("team","团队任务",c.teamCatalog===true?"团队目录已启用；运行、取消和审核依据实际记录。":"需读取原生配置，能力未启用时不会自动运行。",()=>{
      show("team");focus(snapshot?.capabilities?.teamCatalog===true?"catalog-refresh":snapshot?.capabilities?.teamSetup===true?"team-setup-refresh":"native-teams");
    });
    if(c.teamExecutionWave===true)add("wave","并发任务批次",waveConflict(s)?"批次尚未核验结束；只读取核对或使用可用的独立取消操作。":c.runtime!==true||c.teamCatalog!==true?"需先启用团队目录、执行配置和模型服务。":"可选择 1 至 6 项，核验条件后仍需原生确认。",()=>{
      show("team");
      // On a supported but unconfigured host, guide keyboard users to the
      // actual setup reader, not a hidden or disabled batch button.
      const heading=$("team-wave-heading");
      focus(heading?.getClientRects().length?"team-wave-heading":snapshot?.capabilities?.teamSetup===true?"team-setup-refresh":"catalog-refresh");
    });
    if(c.projectTaskExecution===true&&c5Mode(s))add("project-task","受控项目任务","仅实际选定任务；初次请求、受控本机读取及结果披露分别由原生确认。",()=>{show("team");focus("project-task-verify")});
    if(c.nativeLsp===true)add("lsp","本机语言服务","受信进程不是沙箱；启动与文档均需独立原生确认。",()=>{applyFilter("security");focus("native-lsp-read")});
    if(c.pluginManagement===true)add("plugins","签名插件管理","需明确选择本次信任来源；仅管理，不执行插件。",()=>{
      applyFilter("plugins");focus("plugin-management-refresh");
    });
    return routes;
  }
  function renderNativeRoutes(routes){
    if(!nativeNav)return;
    const signature=JSON.stringify(routes.map(({id,title,hint})=>[id,title,hint]));
    if(signature===lastNativeNav)return;
    const focused=nativeNav.contains(document.activeElement)?document.activeElement.id:null;
    lastNativeNav=signature;nativeNav.replaceChildren();
    for(const route of routes){
      const row=el("li"),detail=el("div"),button=el("button","打开");
      detail.append(el("strong",route.title),el("p",route.hint));
      button.type="button";button.id="native-feature-open-"+route.id;button.setAttribute("aria-label","打开"+route.title);
      button.onclick=()=>nativeRoutes().find(r=>r.id===route.id)?.go();
      row.append(detail,button);nativeNav.append(row);
    }
    if(focused){const target=$(focused);if(target&&target.getClientRects().length)target.focus();else $("main").focus();}
  }

  const renderCapabilities = () => {
    if (!capList) return;
    capList.replaceChildren();
    const caps = bridge ? snapshot?.capabilities ?? null : null;
    if (!caps) {
      const row = el("div", undefined, "status-kv-row");
      row.append(el("dt", "运行环境"));
      const dd = el("dd");
      const pill = el("span", bridge ? "尚未取得有效原生快照" : "浏览器本地模式（无原生能力）", "status-pill");
      pill.setAttribute("data-state", "offline");
      dd.append(pill);
      row.append(dd);
      capList.append(row);
      return;
    }
    for (const [flag, label, availableLabel] of capabilityItems) {
      const row = el("div", undefined, "status-kv-row");
      row.append(el("dt", label));
      const dd = el("dd");
      const enabled = caps[flag] === true;
      const pill = el("span", enabled ? availableLabel : flag==="runtime"||flag==="teamCatalog"?"未启用":"未提供", "status-pill");
      pill.setAttribute("data-state", enabled ? "ready" : "disabled");
      dd.append(pill);
      row.append(dd);
      capList.append(row);
    }
  };

  const applyFilter = (requested) => {
    if(typeof requested==="string"&&pills.some(pill=>pill.dataset.settingsFilter===requested))activeFilter=requested;
    if(activeFilter!=="providers"&&activeFilter!=="all")providerView?.discardDraftCredentials();
    let visibleCount = 0;
    const routes=nativeRoutes();
    const offline = document.documentElement.hasAttribute("data-offline");
    for (const pill of pills) {
      pill.setAttribute("aria-pressed", String(pill.dataset.settingsFilter === activeFilter));
    }
    for (const card of cards) {
      const matches = activeFilter === "all" || card.dataset.settingsGroup === activeFilter;
      const supported=card.id==="pi-card"?snapshot?.capabilities?.piSession===true:card.id==="native-feature-nav-card"?routes.length>0:card.id==="native-lsp-card"?snapshot?.capabilities?.nativeLsp===true:card.id!=="plugin-management-card"||snapshot?.capabilities?.pluginManagement===true;
      card.hidden = !matches||!supported;
      const hiddenByOffline = offline && card.id === "purge-card";
      if (matches && supported && !hiddenByOffline) visibleCount++;
    }
    if (emptyHint) emptyHint.hidden = visibleCount > 0;
    renderCapabilities();
    renderNativeRoutes(routes);
    if(typeof nativeLspView!=="undefined")nativeLspView?.update();
  };

  for (const pill of pills) {
    pill.onclick = () => {
      applyFilter(pill.dataset.settingsFilter || "all");
      panel.scrollTop = 0;
    };
  }
  applyFilter();
  return applyFilter;
}
syncProviderPresets = setupProviderPresets();
syncPurgeTemplates = setupPurgeTemplates();
syncModeStrip = setupModeStrip();
syncSettingsStatus = setupSettingsCategories();
transcriptView=createTranscriptView();
teamCatalogView=createTeamCatalogView();
projectTaskView=createProjectTaskView();
providerView=createProviderView();
window.addEventListener("pagehide", () => providerView?.discardDraftCredentials());
modelDiscoveryView=createModelDiscoveryView();
pluginManagementView=createPluginManagementView();
nativeLspView=createNativeLspView();
purgeView=createPurgeView();
nativeHistoryView=createNativeHistoryView();
commandPalette=createCommandPalette();
projectView=createProjectView();
render();
show(view, false);
if (bridge) refreshNative(true);

// pi owns the agent session. Keep the link, draft and readback out of both
// Pixh stores and invalidate every outstanding request when the dialog closes.
function setupPiSession() {
  const modal=$("pi-dialog"), connect=$("pi-connect"), compose=$("pi-compose");
  const field=$("pi-link"), draft=$("pi-text"), log=$("pi-log"), status=$("pi-status");
  const send=$("pi-send"), stop=$("pi-stop"), tools=$("pi-tools");
  const title=$("pi-title"), close=$("pi-close"), thread=$("pi-thread");
  const followThreshold=64;
  const latest=$("pi-latest"), syncLatest=setupScrollBottom(log,latest,followThreshold);
  let link="", current=null, generation=0, timer, notice="";
  let following=true;

  function report(message,state=""){
    if(status.textContent!==message)status.textContent=message;
    status.dataset.state=state;
  }
  function clear(){
    generation++;
    clearTimeout(timer);
    link=field.value=draft.value=notice="";
    draft.style.height="";
    current=null;
    following=true;
    delete modal.dataset.connected;
    close.setAttribute("aria-label","关闭");
    title.textContent="连接本机 pi";
    title.removeAttribute("title");
    $("pi-tool-list").textContent=$("pi-tool-count").textContent=$("pi-model").textContent="";
    report("");
    log.replaceChildren();
    compose.hidden=tools.hidden=thread.hidden=latest.hidden=true;
    tools.open=false;
    connect.hidden=false;
  }
  function controls(){
    send.disabled=!current?.model||current.busy||current.pending||!draft.value.trim();
    stop.disabled=!current?.busy||current.pending;
    if(current){
      stop.hidden=!current.busy;
      send.hidden=current.busy;
    }
  }

  // Keep the reading position stable while a reply streams or the composer grows.
  log.addEventListener("scroll",()=>{
    following=log.scrollHeight-log.clientHeight-log.scrollTop<=followThreshold;
  },{passive:true});
  function alignLog(){
    if(thread.hidden)return;
    if(following)log.scrollTop=log.scrollHeight;
    syncLatest();
  }
  if(typeof ResizeObserver==="function")new ResizeObserver(alignLog).observe(log);

  function renderLog(result){
    const rows=result.partial?[...result.rows,{label:"pi · 正在生成",text:result.partial}]:result.rows;
    if(!rows.length){
      log.replaceChildren(el("p","当前分支暂无可显示的消息。","pi-empty"));
      return;
    }
    // Reuse settled messages so partial text updates do not clear their selection.
    if(log.firstElementChild?.classList.contains("pi-empty"))log.replaceChildren();
    for(const [i,row] of rows.entries()){
      let item=log.children[i];
      if(!item){
        item=el("article");
        item.append(el("strong"),el("p"));
        log.append(item);
      }
      const [label,body]=item.children;
      if(label.textContent!==row.label || !item.className){
        item.className=row.label==="你"?"pi-user":row.label==="pi"||row.label==="pi · 正在生成"?"pi-reply":"pi-event";
        label.textContent=row.label;
        label.classList.toggle("sr-only",row.label==="你");
      }
      if(body.textContent!==row.text)body.textContent=row.text;
    }
    while(log.childElementCount>rows.length)log.lastElementChild.remove();
  }

  function render(result){
    const first=compose.hidden;
    if(first){
      modal.dataset.connected="";
      close.setAttribute("aria-label","断开并关闭");
      tools.hidden=thread.hidden=compose.hidden=false;
    }
    if(!current||current.provider!==result.provider||current.model!==result.model){
      const model=[result.provider,result.model].filter(Boolean).join(" / ")||"本机 pi";
      title.textContent=title.title=$("pi-model").textContent=model;
    }
    if(!current||current.tools.length!==result.tools.length||result.tools.some((name,i)=>name!==current.tools[i])){
      $("pi-tool-count").textContent=String(result.tools.length);
      $("pi-tool-list").textContent=result.tools.join("、")||"工具已关闭";
    }
    if(!current||current.revision!==result.revision||current.partial!==result.partial)renderLog(result);
    current=result;
    if(notice)report(notice,"warning");
    else if(result.pending)report("等待终端确认","warning");
    else if(result.busy)report("pi 正在运行…","ready");
    else if(result.model)report("已连接 · 仅显示近期记录","ready");
    else report("请在 pi 终端选择模型","warning");
    controls();
    alignLog();
    if(first)draft.focus();
  }
  async function refresh(id){
    if(id!==generation||!modal.open||!link)return;
    try{
      const data=await bridge.piSession(snapshot,link,"read");
      if(id!==generation||!modal.open)return;
      render(data);
      timer=setTimeout(()=>refresh(id),data.busy?400:1500);
    }catch{
      if(id!==generation)return;
      clear();
      report("连接失败或已断开。请在原 pi 会话中重新运行 /pixh 并粘贴链接。","error");
      field.focus();
    }
  }
  async function act(action){
    if(!current||!modal.open||(action==="send"?send:stop).disabled)return;
    const id=++generation, expected=current.revision, text=action==="send"?draft.value:null;
    clearTimeout(timer);
    current=null;
    controls();
    report("请在 pi 终端核对并确认。","warning");
    try{
      await bridge.piSession(snapshot,link,action,expected,text);
      if(id!==generation)return;
      if(text!==null&&draft.value===text){
        draft.value="";
        draft.style.height="";
      }
      notice="";
    }catch{
      if(id!==generation)return;
      notice="操作未确认，请先在 pi 终端核对结果。";
    }
    await refresh(id);
  }
  $("pi-open").onclick=()=>{
    if(snapshot?.capabilities?.piSession!==true)return;
    clear();
    modal.showModal();
  };
  connect.onsubmit=e=>{
    e.preventDefault();
    if(connect.hidden)return;
    link=field.value.trim();
    field.value="";
    if(!link)return;
    connect.hidden=true;
    report("正在核对本机 pi 会话…");
    refresh(++generation);
  };
  draft.oninput=()=>{
    notice="";
    draft.style.height="";
    if(draft.value)draft.style.height=draft.scrollHeight+"px";
    controls();
  };
  compose.onsubmit=e=>{e.preventDefault();act("send")};
  stop.onclick=()=>act("stop");
  modal.onkeydown=e=>{
    e.stopPropagation();
    if(e.target===draft&&e.key==="Enter"&&!e.isComposing&&(e.ctrlKey||e.metaKey)){
      e.preventDefault();
      if(!e.repeat)act("send");
    }
  };
  close.onclick=()=>modal.close();
  modal.onclose=clear;
  window.addEventListener("pagehide",()=>{modal.close();clear()});
}
setupPiSession();
