// Feature-only actual embedded transcript workflow. Uses existing controls
// and production IPC; never supplies a fake row or claims a provider reply.
(() => {
  if (window.top !== window) return;
  const TEXT="  PIXH 原生记录 😀  ", TITLE="CI transcript scope";
  const visible=node=>{
    if(!node||!node.isConnected||node.hidden)return false;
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
  const el=id=>document.getElementById(id), text=(id,value)=>el(id)?.textContent?.trim()===value;
  const show=name=>document.querySelector(`button[data-view="${name}"]`).click();
  const enabled=node=>visible(node)&&!node.disabled;
  const button=key=>document.querySelector(`#native-teams [data-native-action="${key}"]`);
  const ready=()=>el("native-teams")?.getAttribute("aria-busy")==="false";
  const transcriptReady=()=>el("native-chat")?.getAttribute("aria-busy")==="false";
  const rows=()=>[...document.querySelectorAll("#transcript-entries article")];
  const rendered=n=>rows().length===n&&rows().every(r=>visible(r)&&r.firstChild?.nodeValue===TEXT&&
    r.querySelector("small")?.textContent==="我的原生记录 · 未调用模型"&&!r.classList.contains("assistant-entry"));
  const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
  const until=async(predicate,deadline)=>{
    while(performance.now()<deadline){if(predicate())return;await sleep(50)}
    throw Error("native transcript observation timed out");
  };
  const invoke=(command,payload)=>window.pixhHost.invoke(command,payload);
  const snapshot=()=>invoke("get_snapshot",{});
  const exactState=(s,count,selected,revision)=>s?.schema===1&&s.revision===revision&&s.selectedWorkspaceId===selected&&
    Array.isArray(s.workspaces)&&s.workspaces.length===count&&s.workspaces[0].id==="1"&&s.workspaces[0].workspaceEpoch==="1"&&
    s.workspaces[0].title==="本地工作区"&&(count===1||(s.workspaces[1].id==="2"&&s.workspaces[1].workspaceEpoch==="2"&&s.workspaces[1].title===TITLE))&&
    Array.isArray(s.runs)&&s.runs.length===0&&s.capabilities?.runtime===false&&s.capabilities?.teams===true&&
    s.capabilities?.workspaces===true&&s.capabilities?.transcript===true&&
    Object.keys(s.capabilities).sort().join(",")==="runtime,teams,transcript,workspaces";
  const page=(workspaceId,workspaceEpoch,expectedRevision,afterRevision=0,limit=1)=>
    invoke("read_transcript",{workspaceId,workspaceEpoch,expectedRevision,afterRevision,limit});
  const exactPage=(p,workspace,revision,id,messageRevision,next)=>p.workspaceId===workspace&&p.workspaceEpoch===workspace&&
    p.revision===revision&&Array.isArray(p.entries)&&p.entries.length===(id===null?0:1)&&p.nextAfterRevision===next&&
    (id===null||(p.entries[0].id===id&&p.entries[0].revision===messageRevision&&p.entries[0].role==="user"&&
      p.entries[0].replyTo===null&&p.entries[0].text===TEXT));
  const load=async(deadline,n)=>{
    await until(()=>enabled(el("transcript-refresh")),deadline);
    el("transcript-refresh").click();
    await until(()=>transcriptReady()&&enabled(el("transcript-input"))&&
      text("transcript-status",n?"原生记录已核验。不会调用模型。":"此工作区尚无原生记录。")&&rendered(n),deadline);
  };
  const save=async(deadline,n)=>{
    const input=el("transcript-input");input.value=TEXT;input.dispatchEvent(new Event("input",{bubbles:true}));
    await until(()=>enabled(el("transcript-save")),deadline);
    el("transcript-save").click();
    await until(()=>transcriptReady()&&text("transcript-status","原生记录已核验。不会调用模型。")&&
      el("transcript-input").value===""&&rendered(n),deadline);
  };
  const select=async(id,deadline)=>{
    show("team");
    await until(()=>ready()&&visible(el("native-workspace-choice")),deadline);
    const choice=el("native-workspace-choice");
    choice.value=id;choice.dispatchEvent(new Event("change",{bubbles:true}));
    await until(()=>ready()&&enabled(button("workspace-select")),deadline);
    button("workspace-select").click();
    await until(()=>ready()&&el("native-teams").textContent.includes("当前工作区："+(id==="1"?"本地工作区":TITLE)+" · #"+id),deadline);
  };
  // Best-effort observer telemetry, separate from the final receipt. Never
  // logs exception text or changes behavior if the bridge is unavailable.
  let phase=120;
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
      mark(120);
      await until(()=>document.readyState==="complete"&&document.title==="Pixh"&&visible(el("sidebar"))&&visible(el("composer"))&&
        text("connection","原生状态已读取"),deadline);
      mark(121);
      if(!exactState(await snapshot(),1,"1",2))throw Error("initial state mismatch");
      mark(122);
      show("native-chat");await load(deadline,0);
      mark(123);
      await save(deadline,1);
      if(!exactState(await snapshot(),1,"1",3)||!exactPage(await page("1","1",3),"1",3,"3",3,null))throw Error("first message mismatch");
      mark(124);
      await save(deadline,2);
      if(!exactState(await snapshot(),1,"1",4)||!exactPage(await page("1","1",4),"1",4,"3",3,3)||
        !exactPage(await page("1","1",4,3),"1",4,"4",4,null))throw Error("duplicate text identity mismatch");
      // New workspace has no transcript; selecting it must not show or
      // expose the first scope's actual messages.
      mark(125);
      show("team");await until(()=>ready()&&visible(el("native-workspace-title")),deadline);
      const title=el("native-workspace-title");title.value=TITLE;title.dispatchEvent(new Event("input",{bubbles:true}));
      await until(()=>ready()&&enabled(button("workspace-create")),deadline);button("workspace-create").click();
      await until(()=>ready()&&el("native-workspace-choice")&&[...el("native-workspace-choice").options].some(o=>o.value==="2"&&o.textContent===TITLE+" · #2"),deadline);
      if(!exactState(await snapshot(),2,"1",5))throw Error("workspace creation mismatch");
      mark(126);
      await select("2",deadline);if(!exactState(await snapshot(),2,"2",6))throw Error("workspace selection mismatch");
      mark(127);
      show("native-chat");await load(deadline,0);
      if(!exactPage(await page("2","2",6),"2",6,null,null,null))throw Error("nonempty second scope");
      mark(128);
      let denied=false;try{await page("1","1",6)}catch(_){denied=true}
      if(!denied)throw Error("inactive scope unexpectedly readable");
      mark(129);
      await select("1",deadline);if(!exactState(await snapshot(),2,"1",7))throw Error("workspace restore mismatch");
      mark(130);
      show("native-chat");await load(deadline,2);
      if(!exactPage(await page("1","1",7),"1",7,"3",3,3)||!exactPage(await page("1","1",7,3),"1",7,"4",4,null))throw Error("restored transcript mismatch");
      mark(131);
      await window.__TAURI__.core.invoke("report_native_smoke",{});
    } catch (_) { mark(phase,true); }
  })();
})();
