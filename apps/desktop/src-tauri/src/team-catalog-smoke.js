/* Private fixed observer. Exercise actual workbench controls, not direct
 * catalog mutations. Native side validates every receipt and cold reopen. */
(() => {
  if (window.top !== window) return;
  let step=100;
  const delay=()=>new Promise(resolve=>setTimeout(resolve,50));
  const invoke=(command,payload={})=>window.__TAURI__?.core?.invoke(command,payload);
  const diagnostic=async(failed=false)=>{try{await invoke("team_catalog_smoke_diagnostic",{code:step,failed})}catch{}};
  async function until(predicate){for(let i=0;i<100;i++){const v=predicate();if(v)return v;await delay()}throw Error("private team observer predicate")}
  const by=id=>document.getElementById(id);
  function rendered(el){return el&&!el.hidden&&el.getClientRects().length>0&&!el.matches(":disabled")}
  async function control(id){
    const el=await until(()=>rendered(by(id))?by(id):null);
    el.scrollIntoView({block:"nearest",inline:"nearest"});
    await until(()=>{const r=el.getBoundingClientRect();return r.top>=-1&&r.left>=-1&&r.bottom<=innerHeight+1&&r.right<=innerWidth+1});
    return el;
  }
  async function click(id){(await control(id)).click()}
  async function fill(id,value){const el=await control(id);el.value=value;el.dispatchEvent(new Event("input",{bubbles:true}))}
  async function revision(rev){await until(()=>by("catalog-status")?.textContent==="原生目录已核验 · 版本 "+rev)}
  async function checkbox(title,checked){const label=await until(()=>[...by("catalog-editor").querySelectorAll("label")].find(l=>l.textContent===title&&rendered(l.querySelector("input[type=checkbox]"))));const c=label.querySelector("input");c.scrollIntoView({block:"nearest",inline:"nearest"});if(c.checked!==checked)c.click()}
  async function stage(next){step=next;await diagnostic()}
  async function run(){
    try{
      await until(()=>document.title==="Pixh"&&by("connection")?.textContent==="原生状态已读取"&&window.__TAURI__?.core?.invoke);
      await stage(100);
      // At narrow widths the real navigation button must be used.
      if(rendered(by("open-nav")))await click("open-nav");
      const nav=await until(()=>document.querySelector('[data-view="team"]'));
      if(!rendered(nav))throw Error("team navigation unavailable");
      nav.click();await click("catalog-refresh");await revision(2);await stage(101);
      await click("catalog-create-member");await fill("catalog-field-kind","agent-seat");await fill("catalog-field-name","Fixture dev");await fill("catalog-field-roleLabel","Planned");await click("catalog-save");await revision(3);await stage(102);
      await click("catalog-member-edit-3");await fill("catalog-field-roleLabel","Plan revised");await click("catalog-save");await revision(4);await stage(103);
      await click("catalog-create-task");await fill("catalog-field-kind","planned-execution");await fill("catalog-field-title","Fixture build");await fill("catalog-field-description","Fixed catalog task");await click("catalog-save");await revision(5);await stage(104);
      await click("catalog-assign-5");await fill("catalog-field-memberId","3");await click("catalog-save");await revision(6);
      await until(()=>{const text=by("catalog-board").textContent;return text.includes("执行条件已满足（未启动）")&&text.includes("负责人：Fixture dev · #3")});await stage(105);
      await click("catalog-create-task");await fill("catalog-field-title","Fixture review");await checkbox("Fixture build · #5",true);await click("catalog-save");await revision(7);
      await until(()=>{const text=by("catalog-board").textContent;return text.includes("等待依赖")&&text.includes("依赖：Fixture build · #5")&&text.includes("等待：Fixture build · #5")});await stage(106);
      // UI refuses a cycle before any IPC; native fixed sequence separately
      // refuses unexpected or replayed edit payloads.
      await click("catalog-set-dependencies-5");await checkbox("Fixture review · #7",true);await until(()=>by("catalog-save").matches(":disabled"));await click("catalog-cancel");await stage(107);
      await click("catalog-set-dependencies-7");await checkbox("Fixture build · #5",false);await click("catalog-save");await revision(8);await stage(108);
      await click("catalog-edit-task-7");await fill("catalog-field-title","Fixture final");await click("catalog-save");await revision(9);await stage(109);
      await until(()=>by("catalog-board").textContent.includes("Fixture final · #7")&&by("catalog-board").textContent.includes("Plan revised")&&!by("catalog-editor").querySelector("form"));
      if(document.documentElement.scrollWidth>innerWidth||!by("catalog-status").getClientRects().length||!by("task-list").textContent.includes("暂无任务"))throw Error("team proof layout or local board");
      await stage(110);await invoke("team_catalog_smoke_finish");
    }catch{await diagnostic(true)}
  }
  if(document.readyState==="loading")document.addEventListener("DOMContentLoaded",run,{once:true});else void run();
})();
