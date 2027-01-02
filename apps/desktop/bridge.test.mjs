import test from "node:test";import assert from "node:assert/strict";import {createBridge,validateSnapshot,cancellationAllowed,queueAllowed,workspaceManagementAllowed,workspaceTitle,selectAllowed,validatePurgeSettings} from "./bridge.mjs";
const s={schema:1,revision:3,workspaces:[{id:"1",workspaceEpoch:"7",title:"Research"}],selectedWorkspaceId:"1",runs:[{id:"2",workspaceId:"1",workspaceEpoch:"7",phase:"queued",cancelRequested:false,resultState:"none"}],capabilities:{runtime:false,teams:true}};
test("validated native readback accepts exact state and rejects cross-workspace runs and malformed revision",()=>{assert.deepEqual(validateSnapshot(s),s);assert.throws(()=>validateSnapshot({...s,revision:-1}));assert.throws(()=>validateSnapshot({...s,runs:[{...s.runs[0],workspaceId:"other"}]}));assert.throws(()=>validateSnapshot({...s,runs:[{...s.runs[0],workspaceEpoch:"6"}]}));assert.throws(()=>validateSnapshot({...s,workspaces:[{...s.workspaces[0],id:"01"}]}));assert.throws(()=>validateSnapshot({...s,workspaces:[{...s.workspaces[0],workspaceEpoch:"0"}]}));assert.equal(createBridge(null),null)});
test("purge settings validate, trim empty rules, and round-trip through the native bridge",async()=>{
  const settings={enabled:true,presetText:"PRESET",presetPosition:"both",rewriteRules:[{from:"  old  ",to:"new",enabled:true},{from:"   ",to:"dropped",enabled:true}]};
  const normalized=validatePurgeSettings(settings);
  assert.deepEqual(normalized,{enabled:true,presetText:"PRESET",presetPosition:"both",rewriteRules:[{from:"old",to:"new",enabled:true}]});
  for(const bad of [
    {...normalized,enabled:"true"},
    {...normalized,presetPosition:"middle"},
    {...normalized,presetText:"x".repeat(65537)},
    {...normalized,rewriteRules:[{from:"a",to:"b",enabled:true,extra:1}]},
    {...normalized,extra:true},
  ])assert.throws(()=>validatePurgeSettings(bad));
  const calls=[];
  const bridge=createBridge({invoke:async(command,payload)=>{calls.push([command,payload]);return {settings:normalized}}});
  assert.deepEqual(await bridge.getPurgeSettings(),normalized);
  assert.deepEqual(await bridge.setPurgeSettings(settings),normalized);
  assert.deepEqual(calls,[["get_purge_settings",{}],["set_purge_settings",{settings:normalized}]]);
});
test("cancel requires admitted state and exact revision, then reads real snapshot",async()=>{let calls=[];const final={...s,revision:4,runs:[{...s.runs[0],cancelRequested:true,phase:"closed"}]};const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_snapshot"?final:undefined}});assert.deepEqual(await b.cancel(s,"2"),final);assert.deepEqual(calls,[["request_cancel",{workspaceId:"1",workspaceEpoch:"7",runId:"2",expectedRevision:3}],["get_snapshot",{}]]);calls=[];await assert.rejects(b.cancel(final,"2"));assert.equal(calls.length,0);assert.equal(cancellationAllowed(s,{...s.runs[0],phase:"dispatch-uncertain"}),false)});
test("uncertain mutation has no automatic retry and no invented success",async()=>{let calls=0;const b=createBridge({invoke:async()=>{calls++;throw Error("offline")}});await assert.rejects(b.cancel(s,"2"));assert.equal(calls,1)});

test("queue gates on declared teams capability and selected scope; readback must be newer and same epoch",async()=>{
 const calls=[],newRun={id:"3",workspaceId:"1",workspaceEpoch:"7",phase:"queued",cancelRequested:false,resultState:"none"};
 const next={...s,revision:4,runs:[...s.runs,newRun]};
 const b=createBridge({invoke:async(c,p)=>{calls.push([c,p]);return c==="get_snapshot"?next:undefined}});
 assert.equal(queueAllowed(s),true);assert.deepEqual(await b.queue(s),next);assert.deepEqual(calls,[["queue_run",{workspaceId:"1",workspaceEpoch:"7",expectedRevision:3}],["get_snapshot",{}]]);
 calls.length=0;await assert.rejects(b.queue({...s,capabilities:{runtime:false,teams:false}}));await assert.rejects(b.queue({...s,selectedWorkspaceId:null}));assert.equal(calls.length,0);
 const running={...s,runs:[{...s.runs[0],phase:"running"}]};assert.equal(cancellationAllowed(running,running.runs[0]),false);assert.equal(cancellationAllowed({...running,capabilities:{runtime:true,teams:true}},running.runs[0]),false);
 for(const stale of [s,{...s,revision:4},{...s,revision:4,workspaces:[{...s.workspaces[0],workspaceEpoch:"8"}],runs:[]}]){
   let attempts=0;const c=createBridge({invoke:async(command)=>{if(command==="queue_run"){attempts++;return}return stale}});
   await assert.rejects(c.queue(s),/outcome unconfirmed/);assert.equal(attempts,1);
 }
});test("accepts exact pixh-host JSON snapshot across all phases, result states, and escaped titles",()=>{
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

test("workspace management is independently capable, title bounded and CAS readback scoped",async()=>{
 const calls=[],enabled={...s,capabilities:{...s.capabilities,workspaces:true}};
 assert.equal(workspaceManagementAllowed(s),false);assert.equal(workspaceManagementAllowed(enabled),true);assert.throws(()=>validateSnapshot({...s,capabilities:{...s.capabilities,workspaces:"true"}}));
 assert.equal(workspaceTitle("  研究 😀  "),"研究 😀");for(const invalid of [" ","😀".repeat(129),"\uD800",null])assert.throws(()=>workspaceTitle(invalid));
 const created={...enabled,revision:4,workspaces:[...s.workspaces,{id:"2",workspaceEpoch:"8",title:"Research"}]};
 let next=created;const bridge=createBridge({invoke:async(command,payload)=>{calls.push([command,payload]);return command==="get_snapshot"?next:undefined}});
 await assert.rejects(bridge.createWorkspace(s,"Research"));assert.equal(calls.length,0);
 assert.deepEqual(await bridge.createWorkspace(enabled," Research "),created);assert.deepEqual(calls,[["create_workspace",{title:"Research",expectedRevision:3}],["get_snapshot",{}]]);
 calls.length=0;assert.equal(selectAllowed(created,"1"),false);await assert.rejects(bridge.selectWorkspace(created,"1"));assert.equal(calls.length,0);
 next={...created,revision:5,selectedWorkspaceId:"2"};assert.deepEqual(await bridge.selectWorkspace(created,"2"),next);assert.deepEqual(calls,[["select_workspace",{workspaceId:"2",workspaceEpoch:"8",expectedRevision:4}],["get_snapshot",{}]]);
 for(const stale of [{...enabled,revision:4},{...created,revision:3},{...created,workspaces:[s.workspaces[0],{id:"2",workspaceEpoch:"8",title:"Other"}]}]){
  next=stale;calls.length=0;await assert.rejects(bridge.createWorkspace(enabled,"Research"),/outcome unconfirmed/);assert.equal(calls.filter(c=>c[0]==="create_workspace").length,1);
 }
 next={...created,revision:5,selectedWorkspaceId:"2",workspaces:[s.workspaces[0],{id:"2",workspaceEpoch:"9",title:"Research"}]};await assert.rejects(bridge.selectWorkspace(created,"2"),/outcome unconfirmed/);
});

test("governance preview refuses invalid samples and malformed native results", async () => {
  const settings={enabled:true,presetPosition:"tail",presetText:"",rewriteRules:[]};
  let calls=0, result={text:"",rewrites:1,presetInjected:false};
  const bridge=createBridge({invoke:async(command,args)=>{
    calls++;
    assert.equal(command,"preview_purge_settings");
    assert.deepEqual(args,{settings,text:"示例"});
    return result;
  }});
  for(const text of [" ","a\0b","中".repeat(22000)])await assert.rejects(bridge.previewPurgeSettings(settings,text));
  assert.equal(calls,0);
  assert.deepEqual(await bridge.previewPurgeSettings(settings,"示例"),result);
  const valid=result;
  for(const extra of [{text:"\0"},{text:"x".repeat(1048577)},{rewrites:-1},{presetInjected:1},{credential:"x"}]){
    result={...valid,...extra};
    await assert.rejects(bridge.previewPurgeSettings(settings,"示例"));
  }
});
