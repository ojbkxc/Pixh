import test from "node:test";import assert from "node:assert/strict";import {createBridge,validateSnapshot,cancellationAllowed} from "./bridge.mjs";
const s={schema:1,revision:3,workspaces:[{id:"1",workspaceEpoch:"7",title:"Research"}],selectedWorkspaceId:"1",runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"running",cancelRequested:false,resultState:"none"}],capabilities:{runtime:false,teams:true}};
test("validated native readback accepts exact state and rejects cross-workspace runs and malformed revision",()=>{assert.deepEqual(validateSnapshot(s),s);assert.throws(()=>validateSnapshot({...s,revision:-1}));assert.throws(()=>validateSnapshot({...s,runs:[{...s.runs[0],workspaceId:"other"}]}));assert.throws(()=>validateSnapshot({...s,runs:[{...s.runs[0],workspaceEpoch:"6"}]}));assert.throws(()=>validateSnapshot({...s,workspaces:[{...s.workspaces[0],id:"01"}]}));assert.throws(()=>validateSnapshot({...s,workspaces:[{...s.workspaces[0],workspaceEpoch:"0"}]}));assert.equal(createBridge(null),null)});
test("cancel requires admitted state and exact revision, then reads real snapshot",async()=>{let calls=[];const final={...s,revision:4,runs:[{...s.runs[0],cancelRequested:true,phase:"stopping"}]};const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_snapshot"?final:undefined}});assert.deepEqual(await b.cancel(s,"2"),final);assert.deepEqual(calls,[["request_cancel",{workspaceId:"1",workspaceEpoch:"7",runId:"2",expectedRevision:3}],["get_snapshot",{}]]);calls=[];await assert.rejects(b.cancel(final,"2"));assert.equal(calls.length,0);assert.equal(cancellationAllowed(s,{...s.runs[0],phase:"dispatch-uncertain"}),false)});
test("uncertain mutation has no automatic retry and no invented success",async()=>{let calls=0;const b=createBridge({invoke:async()=>{calls++;throw Error("offline")}});await assert.rejects(b.cancel(s,"2"));assert.equal(calls,1)});
test("accepts exact pixh-host JSON snapshot across all phases, result states, and escaped titles",()=>{
  const raw='{"schema":1,"revision":12,"workspaces":[{"id":"1","workspaceEpoch":"7","title":"Research \\"A\\" \\\\ line\\n1"}],"selectedWorkspaceId":"1","runs":[{"id":"1","workspaceId":"1","workspaceEpoch":"7","phase":"queued","cancelRequested":false,"resultState":"none"},{"id":"2","workspaceId":"1","workspaceEpoch":"7","phase":"dispatch-uncertain","cancelRequested":false,"resultState":"none"},{"id":"3","workspaceId":"1","workspaceEpoch":"7","phase":"running","cancelRequested":false,"resultState":"unreviewed"},{"id":"4","workspaceId":"1","workspaceEpoch":"7","phase":"stopping","cancelRequested":true,"resultState":"rejected"},{"id":"5","workspaceId":"1","workspaceEpoch":"7","phase":"closed","cancelRequested":true,"resultState":"accepted"}],"capabilities":{"runtime":false,"teams":true}}';
  const parsed=validateSnapshot(JSON.parse(raw));
  assert.equal(parsed.revision,12);
  assert.equal(parsed.workspaces[0].title,'Research "A" \\ line\n1');
  assert.deepEqual(parsed.runs.map(r=>[r.phase,r.resultState]),[
    ["queued","none"],
    ["dispatch-uncertain","none"],
    ["running","unreviewed"],
    ["stopping","rejected"],
    ["closed","accepted"],
  ]);
});
