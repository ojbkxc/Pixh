// Feature-only CI observer: exercises actual embedded UI controls and
// the real typed native IPC without inserting a marker or fake view state.
(() => {
  if (window.top !== window) return;
  const TITLE="CI smoke workspace";
  const visible = node => {
    if (!node || !node.isConnected || node.hidden) return false;
    let box=node.getBoundingClientRect();
    const style=getComputedStyle(node);
    if(box.width<=0||box.height<=0||style.display==="none"||style.visibility!=="visible")return false;
    const inViewport=()=>box.bottom>0&&box.top<innerHeight&&box.right>0&&box.left<innerWidth;
    // A real desktop may constrain the requested window. Scroll rendered
    // controls/record rows as a user would, then still verify geometry.
    if(!inViewport()&&node.matches("button,input,select,textarea,article")){
      node.scrollIntoView({block:"nearest",inline:"nearest"});
      box=node.getBoundingClientRect();
    }
    return inViewport();
  };
  const text=(selector,value)=>document.querySelector(selector)?.textContent?.trim()===value;
  const panel=()=>document.querySelector("#native-teams");
  const button=key=>document.querySelector(`#native-teams [data-native-action="${key}"]`);
  const ready=()=>panel()?.getAttribute("aria-busy")==="false";
  const enabled=key=>visible(button(key))&&!button(key).disabled;
  const cardContains=(button,value)=>button?.closest("article")?.textContent?.includes(value)===true;
  const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
  const until=async(predicate,deadline)=>{
    while(performance.now()<deadline){if(predicate())return;await sleep(50)}
    throw Error("native smoke observation timed out");
  };
  const basis=(s,count,selected,revision)=>s?.schema===1 && s.revision===revision && s.selectedWorkspaceId===selected &&
    Array.isArray(s.workspaces) && s.workspaces.length===count &&
    s.workspaces[0].id==="1" && s.workspaces[0].workspaceEpoch==="1" && s.workspaces[0].title==="本地工作区" &&
    (count===1 || (s.workspaces[1].id==="2" && s.workspaces[1].workspaceEpoch==="2" && s.workspaces[1].title===TITLE)) &&
    Array.isArray(s.runs) && s.capabilities?.runtime===false && s.capabilities?.teams===true && s.capabilities?.workspaces===true &&
    Object.keys(s).sort().join(",")==="capabilities,revision,runs,schema,selectedWorkspaceId,workspaces" &&
    Object.keys(s.capabilities).sort().join(",")==="runtime,teams,workspaces";
  const exactRun=(s,phase,cancelled,revision)=>basis(s,2,"2",revision) &&
    s.runs.length===1 && s.runs[0].id==="1" && s.runs[0].workspaceId==="2" &&
    s.runs[0].workspaceEpoch==="2" && s.runs[0].phase===phase &&
    s.runs[0].cancelRequested===cancelled && s.runs[0].resultState==="none";
  const snapshot=()=>window.pixhHost.invoke("get_snapshot",{});
  // Best-effort observer telemetry, separate from the final receipt. Never
  // logs exception text or changes behavior if the bridge is unavailable.
  let phase=100;
  function mark(code, failed=false) {
    phase=code;
    try {
      window.__TAURI__?.core?.invoke("report_native_smoke",
        failed?{observerFailure:code}:{observerStage:code})?.catch(()=>{});
    } catch (_) {}
  }
  (async()=>{
    const deadline=performance.now()+30000;
    try {
      mark(100);
      await until(()=>document.readyState==="complete"&&document.title==="Pixh"&&
        visible(document.querySelector("#sidebar"))&&visible(document.querySelector("#composer"))&&
        visible(document.querySelector("#prompt"))&&text("#connection","原生状态已读取"),deadline);
      mark(101);
      let actual=await snapshot();
      if(!basis(actual,1,"1",2)||actual.runs.length!==0)throw Error("initial snapshot mismatch");
      mark(102);
      document.querySelector('button[data-view="team"]').click();
      await until(()=>visible(panel())&&ready()&&text("#native-teams > p","原生任务队列可用；尚未连接执行运行时。")&&
        visible(document.querySelector("#native-workspace-title")),deadline);
      mark(103);
      const input=document.querySelector("#native-workspace-title");
      input.value=TITLE; input.dispatchEvent(new Event("input",{bubbles:true}));
      await until(()=>ready()&&enabled("workspace-create"),deadline);
      mark(104);
      button("workspace-create").click();
      await until(()=>ready()&&[...document.querySelector("#native-workspace-choice")?.options??[]].some(o=>o.value==="2"&&o.textContent===TITLE+" · #2")&&
        panel()?.textContent.includes("当前工作区：本地工作区 · #1"),deadline);
      actual=await snapshot();
      if(!basis(actual,2,"1",3)||actual.runs.length!==0)throw Error("create snapshot mismatch");
      mark(105);
      const choice=document.querySelector("#native-workspace-choice");
      choice.value="2"; choice.dispatchEvent(new Event("change",{bubbles:true}));
      await until(()=>ready()&&enabled("workspace-select"),deadline);
      mark(106);
      button("workspace-select").click();
      await until(()=>ready()&&panel()?.textContent.includes("当前工作区："+TITLE+" · #2")&&enabled("queue"),deadline);
      actual=await snapshot();
      if(!basis(actual,2,"2",4)||actual.runs.length!==0)throw Error("select snapshot mismatch");
      mark(107);
      button("queue").click();
      await until(()=>ready()&&enabled("cancel:1")&&cardContains(button("cancel:1"),"运行 #1 · 排队中 · 无结果"),deadline);
      if(!exactRun(await snapshot(),"queued",false,5))throw Error("queue snapshot mismatch");
      mark(108);
      button("cancel:1").click();
      await until(()=>ready()&&visible(button("cancel:1"))&&button("cancel:1").disabled&&
        cardContains(button("cancel:1"),"运行 #1 · 已关闭 · 无结果"),deadline);
      if(!exactRun(await snapshot(),"closed",true,6))throw Error("cancel snapshot mismatch");
      mark(109);
      document.querySelector('button[data-view="chat"]').click();
      await until(()=>visible(document.querySelector("#composer"))&&visible(document.querySelector("#prompt")),deadline);
      mark(110);
      await window.__TAURI__.core.invoke("report_native_smoke",{});
    } catch (_) { mark(phase,true); }
  })();
})();
