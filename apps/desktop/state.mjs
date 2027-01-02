// Original local-only state, immutable updates; no transport, secrets, or agent execution.
export const SCHEMA=1;
export const TASK_STATES=Object.freeze(["todo","doing","done"]);
const now=()=>new Date().toISOString();
const id=()=>globalThis.crypto.randomUUID();
const own=(x,k)=>Object.prototype.hasOwnProperty.call(x,k);
const obj=x=>x!==null&&typeof x==="object"&&!Array.isArray(x);
const bounded=(s,n)=>typeof s==="string"&&s.length<=n;
const text=(s,n)=>{if(typeof s!=="string"||!s.trim()||s.trim().length>n)throw new TypeError("invalid text");return s.trim()};
export function createWorkspace(){return {schema:SCHEMA,theme:"system",active:null,conversations:[],tasks:[]}}
export function validateWorkspace(s){
  if(!obj(s)||s.schema!==SCHEMA||!["system","light","dark"].includes(s.theme)||!Array.isArray(s.conversations)||!Array.isArray(s.tasks)||s.conversations.length>1000||s.tasks.length>5000)throw Error("unsupported workspace");
  const ids=new Set(),validId=x=>bounded(x,80)&&x.length>0&&!ids.has(x)&&!!ids.add(x);
  for(const c of s.conversations){
    if(!obj(c)||!validId(c.id)||!bounded(c.title,80)||!Array.isArray(c.messages)||c.messages.length>5000)throw Error("invalid conversation");
    if (own(c, "pinned") && typeof c.pinned !== "boolean") throw Error("invalid pin");
    for(const m of c.messages)if(!obj(m)||!validId(m.id)||m.kind!=="local-note"||!bounded(m.text,20000)||!bounded(m.createdAt,40))throw Error("invalid message");
  }
  // Forks are always prepended. A parent must be older than its children.
  const older = new Set();
  for (let i = s.conversations.length - 1; i >= 0; i--) {
    const c = s.conversations[i];
    if (own(c, "branchParent") && !older.has(c.branchParent)) throw Error("invalid branch parent");
    older.add(c.id);
  }
  for(const t of s.tasks)if(!obj(t)||!validId(t.id)||!bounded(t.title,160)||!bounded(t.owner,80)||!TASK_STATES.includes(t.status))throw Error("invalid task");
  if(s.active!==null&&!s.conversations.some(c=>c.id===s.active))throw Error("invalid active conversation");
  return s;
}
export function addConversation(s,makeId=id){const c={id:makeId(),title:"新对话",messages:[]};return {...s,active:c.id,conversations:[c,...s.conversations]};}
export function selectConversation(s,key){if(!s.conversations.some(c=>c.id===key))throw Error("unknown conversation");return {...s,active:key};}
export function renameConversation(s,key,title){if(!s.conversations.some(c=>c.id===key))throw Error("unknown conversation");const nextTitle=text(title,80);return {...s,conversations:s.conversations.map(c=>c.id===key?{...c,title:nextTitle}:c)};}
export function deleteConversation(s, key) {
  if (!s.conversations.some(c => c.id === key)) throw Error("unknown conversation");
  // Direct children become independent roots. Never imply a different source.
  const conversations = s.conversations.filter(c => c.id !== key).map(c => {
    if (c.branchParent !== key) return c;
    const {branchParent, ...root} = c;
    return root;
  });
  const active = s.active === key ? conversations[0]?.id ?? null : s.active;
  return {...s, active, conversations};
}

// Iterate even for deeply nested local histories. Older siblings stay first.
export function branchTree(s) {
  const byId = new Map(), children = new Map();
  for (const c of s.conversations) {
    byId.set(c.id, c);
    if (!c.branchParent) continue;
    if (!children.has(c.branchParent)) children.set(c.branchParent, []);
    children.get(c.branchParent).push(c);
  }
  let root = byId.get(s.active);
  if (!root) return [];
  while (root.branchParent) root = byId.get(root.branchParent);
  const pending = [{conversation: root, depth: 0}], rows = [];
  while (pending.length) {
    const row = pending.pop();
    rows.push(row);
    for (const child of children.get(row.conversation.id) ?? []) {
      pending.push({conversation: child, depth: row.depth + 1});
    }
  }
  return rows;
}

export function toggleConversationPin(s, key) {
  if (!s.conversations.some(c => c.id === key)) throw Error("unknown conversation");
  return {...s, conversations: s.conversations.map(c =>
    c.id === key ? {...c, pinned: !c.pinned} : c)};
}

export function filterConversations(conversations, query) {
  // This is a view over creation order. Unpinning restores the original order.
  const needle = typeof query === "string" ? query.trim().toLowerCase() : "";
  const pinned = [], others = [];
  for (const c of conversations) {
    if (needle && !c.title.toLowerCase().includes(needle) &&
        !c.messages.some(m => m.text.toLowerCase().includes(needle))) continue;
    (c.pinned ? pinned : others).push(c);
  }
  return pinned.concat(others);
}

export function appendLocalNote(s,value,makeId=id,clock=now){
  const body=text(value,20000);
  if(s.active===null)s=addConversation(s,makeId);
  return {...s,conversations:s.conversations.map(c=>c.id!==s.active?c:{...c,title:c.messages.length || c.title!=="新对话"?c.title:Array.from(body.replace(/\s+/g," ")).slice(0,36).join(""),messages:[...c.messages,{id:makeId(),kind:"local-note",text:body,createdAt:clock()}]})};
}
export function updateLocalNote(s,conversationId,messageId,value){
  const conv=s.conversations.find(c=>c.id===conversationId);
  if(!conv||!conv.messages.some(m=>m.id===messageId))throw Error("unknown message");
  const body=text(value,20000);
  return {...s,conversations:s.conversations.map(c=>c.id!==conversationId?c:{...c,messages:c.messages.map(m=>m.id!==messageId?m:{...m,text:body})})};
}
export function deleteLocalNote(s,conversationId,messageId){
  const conv=s.conversations.find(c=>c.id===conversationId);
  if(!conv||!conv.messages.some(m=>m.id===messageId))throw Error("unknown message");
  return {...s,conversations:s.conversations.map(c=>c.id!==conversationId?c:{...c,messages:c.messages.filter(m=>m.id!==messageId)})};
}
export function addTask(s,title,owner="",makeId=id){return {...s,tasks:[...s.tasks,{id:makeId(),title:text(title,160),owner:typeof owner==="string"&&owner.length<=80?owner.trim():"",status:"todo"}]};}
export function setTaskStatus(s,key,status){if(!TASK_STATES.includes(status)||!s.tasks.some(t=>t.id===key))throw Error("invalid task change");return {...s,tasks:s.tasks.map(t=>t.id===key?{...t,status}:t)};}
export function deleteTask(s,key){if(!s.tasks.some(t=>t.id===key))throw Error("unknown task");return {...s,tasks:s.tasks.filter(t=>t.id!==key)};}
export function changeTheme(s,theme){if(!["system","light","dark"].includes(theme))throw Error("invalid theme");return {...s,theme};}
export function readLocal(storage,key){const raw=storage.getItem(key);return raw===null?createWorkspace():validateWorkspace(JSON.parse(raw))}
export function writeLocal(storage,key,state){validateWorkspace(state);storage.setItem(key,JSON.stringify(state));return state;}

// Local branches own their history. No references to the original messages
// survive deletion or editing of the source conversation.
export function forkConversation(s, messageId, makeId = id) {
  const source = s.conversations.find(c => c.id === s.active);
  const end = source?.messages.findIndex(m => m.id === messageId) ?? -1;
  if (end < 0) throw Error("unknown branch point");
  const branch = {
    id: makeId(),
    branchParent: source.id,
    title: "分支 · " + Array.from(source.title).slice(0, 36).join(""),
    messages: source.messages.slice(0, end + 1).map(m => ({...m, id: makeId()})),
  };
  return {...s, active: branch.id, conversations: [branch, ...s.conversations]};
}

// Read-only projection of pi-coding-agent v3 JSONL. Keep only display fields.
// Resolve one leaf at a time so shared histories never multiply memory use.
export function piSessionPreview(text) {
  if (typeof text !== "string" || text.length > 1048576) return null;
  const lines = text.trim().split("\n", 4098);
  if (lines.length < 2 || lines.length > 4097) return null;
  const valid = id => typeof id === "string" && id.length > 0 && id.length <= 128;
  const entries = new Map(), leaves = new Set();
  try {
    const header = JSON.parse(lines.shift());
    if (header.type !== "session" || header.version !== 3 || !valid(header.id)) return null;
    for (const line of lines) {
      const {type,id,parentId,message,summary} = JSON.parse(line);
      if (!valid(type) || !valid(id) || entries.has(id) ||
          (parentId !== null && !entries.has(parentId))) return null;
      const rows = [];
      if (type === "message") {
        const {role,content,toolName,isError} = message;
        const label = role === "user" ? "用户" : role === "assistant" ? "助手" :
          role === "toolResult" ? (isError ? "工具失败" : "工具结果") : null;
        if (label) {
          const blocks = Array.isArray(content) ? content : [{type:"text",text:content}];
          const parts = [];
          for (const block of blocks) {
            if (block?.type === "text" && typeof block.text === "string") parts.push(block.text);
            if (role === "assistant" && block?.type === "toolCall" && valid(block.name))
              parts.push("工具调用 · " + block.name);
          }
          const body = parts.join("\n");
          if (body || role === "toolResult") rows.push({
            label:role === "toolResult" && valid(toolName) ? label + " · " + toolName : label,
            body:body || "无文本输出",
          });
        }
      } else if ((type === "compaction" || type === "branch_summary") && typeof summary === "string") {
        rows.push({label:type === "compaction" ? "压缩摘要" : "分支摘要",body:summary});
      }
      entries.set(id,{parentId,rows});
      leaves.delete(parentId);
      leaves.add(id);
    }
  } catch { return null; }
  return {
    leaves:[...leaves],
    branch(id) {
      if (!leaves.has(id)) return [];
      const path = [];
      while (id !== null) {
        const entry = entries.get(id);
        path.push(...entry.rows);
        id = entry.parentId;
      }
      return path.reverse();
    },
  };
}
