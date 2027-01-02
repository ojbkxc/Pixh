import test from "node:test";import assert from "node:assert/strict";import {createWorkspace,addConversation,selectConversation,renameConversation,forkConversation,branchTree,deleteConversation,toggleConversationPin,filterConversations,appendLocalNote,updateLocalNote,deleteLocalNote,addTask,setTaskStatus,deleteTask,changeTheme,validateWorkspace,readLocal,writeLocal} from "./state.mjs";
let seq=0;const id=()=>String(++seq);
test("conversation history contains only actual local notes; never synthetic assistant replies",()=>{let s=appendLocalNote(createWorkspace(),"  real input  ",id,()=> "2026-12-31T00:00:00Z");const first=s.active;assert.equal(s.conversations[0].title,"real input");assert.equal(s.conversations[0].messages[0].kind,"local-note");s=addConversation(s,id);s=selectConversation(s,first);assert.equal(s.conversations.find(c=>c.id===first).messages[0].text,"real input");assert.doesNotThrow(()=>validateWorkspace(s));assert.throws(()=>selectConversation(s,"invalid"));assert.throws(()=>appendLocalNote(s," ",id));});
test("team tasks support manual status, no agent execution",()=>{let s=addTask(createWorkspace(),"Audit","Sam",id);s=setTaskStatus(s,s.tasks[0].id,"doing");assert.equal(s.tasks[0].status,"doing");assert.throws(()=>setTaskStatus(s,s.tasks[0].id,"executed"));assert.throws(()=>setTaskStatus(s,"unknown","done"));});
test("persistence rejects malformed or falsely attributed assistant messages, duplicate ids",()=>{const storage=new Map(),api={getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)};let s=changeTheme(createWorkspace(),"dark");s=appendLocalNote(s,"saved",id);writeLocal(api,"k",s);assert.deepEqual(readLocal(api,"k"),s);s.conversations[0].messages[0].kind="assistant";assert.throws(()=>writeLocal(api,"k",s));assert.equal(readLocal(api,"k").conversations[0].messages[0].kind,"local-note");api.setItem("k","bad");assert.throws(()=>readLocal(api,"k"));});
test("filterConversations matches titles and message bodies case-insensitively",()=>{let s=appendLocalNote(createWorkspace(),"Rust Journal Design",id);s=addConversation(s,id);s=appendLocalNote(s,"UI Polish\nCheck dark mode contrast",id);assert.equal(filterConversations(s.conversations,"").length,2);assert.equal(filterConversations(s.conversations,"   ").length,2);assert.equal(filterConversations(s.conversations,"journal").length,1);assert.equal(filterConversations(s.conversations,"CONTRAST").length,1);assert.equal(filterConversations(s.conversations,"missing").length,0);});
test("deleteConversation updates active selection and rejects unknown ids",()=>{let s=appendLocalNote(createWorkspace(),"First",id);const first=s.active;s=addConversation(s,id);s=appendLocalNote(s,"Second",id);const second=s.active;assert.equal(s.active,second);assert.throws(()=>deleteConversation(s,"unknown"));s=deleteConversation(s,second);assert.equal(s.conversations.length,1);assert.equal(s.active,first);s=deleteConversation(s,first);assert.equal(s.conversations.length,0);assert.equal(s.active,null);assert.doesNotThrow(()=>validateWorkspace(s));});
test("deleteTask removes matching task and rejects unknown ids",()=>{let s=addTask(createWorkspace(),"First","Alice",id);const firstId=s.tasks[0].id;s=addTask(s,"Second","",id);const secondId=s.tasks[1].id;assert.throws(()=>deleteTask(s,"unknown"));s=deleteTask(s,firstId);assert.equal(s.tasks.length,1);assert.equal(s.tasks[0].id,secondId);assert.doesNotThrow(()=>validateWorkspace(s));s=deleteTask(s,secondId);assert.equal(s.tasks.length,0);assert.doesNotThrow(()=>validateWorkspace(s));});
test("renameConversation trims title and rejects unknown id or invalid length",()=>{let s=appendLocalNote(createWorkspace(),"Initial",id);const cid=s.active;s=renameConversation(s,cid,"  Updated title  ");assert.equal(s.conversations[0].title,"Updated title");assert.doesNotThrow(()=>validateWorkspace(s));assert.throws(()=>renameConversation(s,"unknown","Valid"));assert.throws(()=>renameConversation(s,cid,"   "));assert.throws(()=>renameConversation(s,cid,"x".repeat(81)));});

test("fork copies only the selected prefix and survives source deletion", () => {
  let s = createWorkspace();
  for (const text of ["first", "second", "later"]) s = appendLocalNote(s, text, id);
  s = renameConversation(s, s.active, "🌿".repeat(40));
  const before = structuredClone(s);
  const [source] = s.conversations;
  const forked = forkConversation(s, source.messages[1].id, id);
  const [branch] = forked.conversations;
  assert.equal(forked.active, branch.id);
  assert.equal(branch.title, "分支 · " + "🌿".repeat(36));
  assert.deepEqual(branch.messages.map(({id, ...m}) => m),
    source.messages.slice(0, 2).map(({id, ...m}) => m));
  validateWorkspace(forked); // All conversation and message IDs must be unique.
  const continued = appendLocalNote(deleteConversation(forked, source.id), "new", id);
  assert.deepEqual(continued.conversations[0].messages.map(m => m.text), ["first", "second", "new"]);
  assert.deepEqual(s, before);
});

test("fork rejects stale or missing branch points without allocating IDs", () => {
  const s = appendLocalNote(createWorkspace(), "first", id);
  const other = addConversation(s, id);
  const never = () => assert.fail("unexpected allocation");
  assert.throws(() => forkConversation(createWorkspace(), "unknown", never), /unknown branch point/);
  assert.throws(() => forkConversation(s, "missing", never), /unknown branch point/);
  assert.throws(() => forkConversation(other, s.conversations[0].messages[0].id, never), /unknown branch point/);
});

test("a custom title survives the first note and invalid renames leave history untouched", () => {
  const empty = addConversation(createWorkspace(), id);
  const named = renameConversation(empty, empty.active, "  迁移清单  ");
  const saved = appendLocalNote(named, "first body", id);
  assert.equal(saved.conversations[0].title, "迁移清单");
  assert.equal(empty.conversations[0].title, "新对话");
  for (const title of ["  ", "长".repeat(81)]) {
    assert.throws(() => renameConversation(saved, saved.active, title));
  }
  assert.equal(saved.conversations[0].title, "迁移清单");
});

test("pins sort filtered history without reordering records or switching the active draft", () => {
  let s = createWorkspace();
  for (const title of ["First", "Middle", "Last"]) s = appendLocalNote(addConversation(s, id), title, id);
  const order = (s, query) => filterConversations(s.conversations, query).map(c => c.title);
  const oldest = s.conversations.at(-1).id;
  const pinned = toggleConversationPin(s, oldest);
  assert.equal(pinned.active, s.active);
  assert.deepEqual(order(pinned), ["First", "Last", "Middle"]);
  assert.deepEqual(order(pinned, "st"), ["First", "Last"]);
  assert.deepEqual(order(s), ["Last", "Middle", "First"]);
  assert.deepEqual(order(toggleConversationPin(pinned, oldest)), order(s));
  assert.throws(() => toggleConversationPin(s, "missing"));
  const broken = structuredClone(pinned);
  broken.conversations[0].pinned = "false";
  assert.throws(() => validateWorkspace(broken));
});

test("updateLocalNote trims text, preserves metadata, and rejects invalid inputs", () => {
  let s = appendLocalNote(createWorkspace(), "Original note", id, () => "2026-12-31T00:00:00Z");
  s = appendLocalNote(s, "Second note", id, () => "2026-12-31T00:01:00Z");
  const cid = s.active;
  const target = s.conversations[0].messages[0];
  const before = structuredClone(s);
  const updated = updateLocalNote(s, cid, target.id, "  Edited note  ");
  assert.deepEqual(s, before);
  assert.equal(updated.conversations[0].title, "Original note");
  assert.deepEqual(updated.conversations[0].messages[0], {
    id: target.id,
    kind: "local-note",
    text: "Edited note",
    createdAt: "2026-12-31T00:00:00Z",
  });
  assert.equal(updated.conversations[0].messages[1].text, "Second note");
  assert.doesNotThrow(() => validateWorkspace(updated));
  assert.throws(() => updateLocalNote(s, "missing", target.id, "Valid"), /unknown message/);
  assert.throws(() => updateLocalNote(s, cid, "missing", "Valid"), /unknown message/);
  assert.throws(() => updateLocalNote(s, cid, target.id, "   "));
  assert.throws(() => updateLocalNote(s, cid, target.id, "x".repeat(20001)));
  assert.deepEqual(s, before);
});

test("deleteLocalNote removes only the targeted message and keeps conversation intact", () => {
  let s = appendLocalNote(createWorkspace(), "First", id, () => "2026-12-31T00:00:00Z");
  s = appendLocalNote(s, "Second", id, () => "2026-12-31T00:01:00Z");
  const cid = s.active;
  const [first, second] = s.conversations[0].messages;
  const before = structuredClone(s);
  assert.throws(() => deleteLocalNote(s, "missing", first.id), /unknown message/);
  assert.throws(() => deleteLocalNote(s, cid, "missing"), /unknown message/);
  const afterFirst = deleteLocalNote(s, cid, first.id);
  assert.deepEqual(s, before);
  assert.equal(afterFirst.conversations[0].id, cid);
  assert.deepEqual(afterFirst.conversations[0].messages.map(m => m.id), [second.id]);
  assert.doesNotThrow(() => validateWorkspace(afterFirst));
  const empty = deleteLocalNote(afterFirst, cid, second.id);
  assert.equal(empty.active, cid);
  assert.equal(empty.conversations.length, 1);
  assert.deepEqual(empty.conversations[0].messages, []);
  assert.doesNotThrow(() => validateWorkspace(empty));
});

test("local branch tree persists, isolates families and detaches deleted parents", () => {
  let s = appendLocalNote(createWorkspace(), "root", id);
  const root = s.active;
  const fork = () => forkConversation(s, s.conversations.find(c => c.id === s.active).messages[0].id, id);
  s = fork();
  const first = s.active;
  s = fork();
  const nested = s.active;
  s = selectConversation(s, root);
  s = fork();
  const sibling = s.active;
  s = selectConversation(addConversation(s, id), nested);
  s = validateWorkspace(JSON.parse(JSON.stringify(s)));
  const tree = () => branchTree(s).map(row => [row.conversation.id, row.depth]);
  assert.deepEqual(tree(), [[root,0],[first,1],[nested,2],[sibling,1]]);
  s = validateWorkspace(deleteConversation(s, first));
  assert.deepEqual(tree(), [[nested,0]]);
  s = selectConversation(s, root);
  assert.deepEqual(tree(), [[root,0],[sibling,1]]);
});

test("legacy notes load without ancestry and invalid parent chains are rejected", () => {
  const s = appendLocalNote(createWorkspace(), "root", id);
  assert.equal(branchTree(validateWorkspace(s)).length, 1);
  for (const invalid of [s.active, "missing", null, 1]) {
    s.conversations[0].branchParent = invalid;
    assert.throws(() => validateWorkspace(s), /invalid branch parent/);
  }
});
