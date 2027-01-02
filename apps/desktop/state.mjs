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
