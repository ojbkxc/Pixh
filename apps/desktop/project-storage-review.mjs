/** Dormant Pixh storage-review presentation. No IPC, fetch, native authority,
 * startup hook, persistent state or automatic retry. Only a future exact
 * feature-gated native owner may supply validated scalar facts/receipts.
 * Parsing these facts is presentation policy, never proof of their origin.
 */
const record=value=>value!==null&&typeof value==="object"&&!Array.isArray(value);
const exact=(value,keys)=>record(value)&&Object.keys(value).length===keys.length&&keys.every(key=>Object.hasOwn(value,key));
const invalid=()=>{throw Error("invalid native project storage review")};
const id=value=>typeof value==="string"&&/^[1-9][0-9]{0,19}$/.test(value)&&BigInt(value)<=18446744073709551615n;
const revision=value=>Number.isSafeInteger(value)&&value>0;
const count=value=>Number.isSafeInteger(value)&&value>=0;
const scopeKeys=["workspaceId","workspaceEpoch","revision"];
const inactiveKeys=["runtimeEnabled","teamEnabled","executionEnabled","projectExecutionEnabled"];
const allInactive=value=>inactiveKeys.every(key=>value[key]===false);
const sameScope=(left,right)=>scopeKeys.every(key=>left[key]===right[key]);
const validScope=value=>id(value.workspaceId)&&id(value.workspaceEpoch)&&revision(value.revision);
const reviews=new WeakSet();
const factsKeys=["schema","mode",...scopeKeys,"schemaVersion","projectStorage","predecessorVerified","readOnly","migrationEnabled","unresolvedRuns",...inactiveKeys];

export function validateStorageReviewFacts(raw){
  if(!exact(raw,factsKeys)||raw.schema!==1||!validScope(raw)||!allInactive(raw)||!count(raw.unresolvedRuns))invalid();
  const v5=raw.schemaVersion===5&&raw.projectStorage===false&&raw.predecessorVerified===false;
  const v7=raw.schemaVersion===7&&raw.projectStorage===true&&raw.predecessorVerified===true;
  if(raw.mode==="v5-candidate"){
    // Native candidate eligibility is explicit, not inferred from schema,
    // zero unresolved runs, a backup filename, or renderer preference.
    if(!v5||raw.readOnly!==false||raw.migrationEnabled!==true||raw.unresolvedRuns!==0)invalid();
  }else if(raw.mode==="readonly"){
    if(!(v5||v7)||raw.readOnly!==true||raw.migrationEnabled!==false)invalid();
  }else invalid();
  return Object.freeze(Object.fromEntries(factsKeys.map(key=>[key,raw[key]])));
}
const sameFacts=(left,right)=>factsKeys.every(key=>left[key]===right[key]);
const deniedKeys=["status",...scopeKeys,"fromSchema","toSchema"];
const restartKeys=["status",...scopeKeys,"schemaVersion","projectStorage","predecessorVerified","reopenRequired",...inactiveKeys];

function classifyReceipt(raw,facts,denialReadback){
  if(exact(raw,deniedKeys)&&raw.status==="denied"&&validScope(raw)&&sameScope(raw,facts)&&raw.fromSchema===5&&raw.toSchema===7){
    // A denial remains only a denial. Require the native owner to report
    // fresh exact unchanged selected v5 facts; no guessed success.
    const fresh=validateStorageReviewFacts(denialReadback);
    return sameFacts(facts,fresh)?"denied":"unknown";
  }
  if(exact(raw,restartKeys)&&raw.status==="restart-readonly"&&validScope(raw)&&sameScope(raw,facts)&&
     raw.schemaVersion===7&&raw.projectStorage===true&&raw.predecessorVerified===true&&raw.reopenRequired===true&&allInactive(raw))
    return "restart-required";
  // Unknown, malformed, lost/ambiguous result, or mismatched receipt all
  // terminate this presentation. Never accept a later replayed receipt.
  return "unknown";
}

/** A review instance is volatile and single-use. Do not re-create it to
 * retry a prior pending/unknown operation; the native owner is authoritative.
 */
export function createStorageReview(raw){
  let facts=null,phase="blocked";
  try{
    facts=validateStorageReviewFacts(raw);
    phase=facts.mode==="v5-candidate"?"ready":facts.schemaVersion===7?"verified-readonly":"readonly-v5";
  }catch{/* Fixed blocked presentation, no raw data/error text. */}
  const snapshot=()=>Object.freeze({phase,facts,canRequest:phase==="ready"});
  const review=Object.freeze({
    snapshot,
    begin(){
      if(phase!=="ready")return null;
      phase="pending";
      return Object.freeze({workspaceId:facts.workspaceId,workspaceEpoch:facts.workspaceEpoch,expectedRevision:facts.revision});
    },
    settle(receipt,denialReadback=null){
      if(phase!=="pending")return snapshot();
      try{phase=classifyReceipt(receipt,facts,denialReadback)}catch{phase="unknown"}
      return snapshot();
    },
    fail(){
      if(phase==="pending")phase="unknown";
      return snapshot();
    }
  });
  reviews.add(review);
  return review;
}

const COPY=Object.freeze({
  zh:Object.freeze({
    title:"项目存储核验",scope:"工作区",epoch:"工作区代次",revision:"目录版本",schema:"存储结构版本",priorSchema:"提交前核验的存储结构",unresolved:"未结束运行",
    inactive:"本核验不会启用模型、团队执行或项目工具，也不会自动读取项目文件或发送数据。",
    action:"请求原生升级确认",help:"确认迁移后，Pixh 将关闭。请使用同一应用的存储核验模式重新打开，只读检查结果。",
    blocked:["无法核验原生存储状态。","未发起升级；请在原生应用中重新核验。"],
    ready:["已取得当前 v5 目录的核验状态。","仅可请求一次原生升级确认；是否允许升级由系统原生确认和当前目录状态决定。"],
    pending:["正在等待原生确认或结果…","不要重复提交。Pixh 可能在确认后关闭。"],
    denied:["已拒绝升级，目录核验状态未改变。","本次操作已结束，没有执行升级。"],
    unknown:["升级结果尚未确认。","不要重试或恢复旧状态；需要关闭 Pixh 并重新进入只读核验模式。"],
    "restart-required":["已核验升级提交回执。","必须关闭并重新进入只读核验模式；尚未验证重启或重新打开。"],
    "readonly-v5":["已核验 v5 存储，只读。","此模式不能升级或写入目录。"],
    "verified-readonly":["已核验 v7 存储和前置备份，只读。","这不是执行权限，也不意味着恢复正常读写；不会自动迁移或启用模型。"]
  }),
  en:Object.freeze({
    title:"Project storage review",scope:"Workspace",epoch:"Workspace epoch",revision:"Catalog revision",schema:"Storage schema",priorSchema:"Storage schema verified before request",unresolved:"Unresolved runs",
    inactive:"This review does not enable models, team execution or project tools, or automatically read project files or send data.",
    action:"Request native migration confirmation",help:"After an approved migration, Pixh will close. Reopen the same app in storage review mode to verify the result read-only.",
    blocked:["Native storage state could not be verified.","No migration was requested. Review it again in the native app."],
    ready:["Current v5 catalog review facts are available.","You can request one native confirmation. The OS dialog and current catalog state determine whether migration is allowed."],
    pending:["Waiting for native confirmation or an outcome…","Do not submit again. Pixh may close after approval."],
    denied:["Migration denied; the verified catalog facts are unchanged.","This operation is finished. No migration was applied."],
    unknown:["Migration outcome is not confirmed.","Do not retry or restore old state. Close Pixh and reopen in read-only review mode."],
    "restart-required":["The migration commit receipt was verified.","Close and reopen in read-only review mode. Restart and reopen have not yet been verified."],
    "readonly-v5":["v5 storage verified, read-only.","This mode cannot migrate or write the catalog."],
    "verified-readonly":["v7 storage and its predecessor backup verified, read-only.","This grants no execution or ordinary write access. No model is enabled and no migration starts automatically."]
  })
});

export function storageReviewPresentation(review,locale="zh"){
  if(!reviews.has(review)||!(locale==="zh"||locale==="en"))invalid();
  const copy=COPY[locale];
  const state=review.snapshot();
  const [status,hint]=copy[state.phase];
  const f=state.facts;
  return Object.freeze({
    title:copy.title,status,hint,inactive:copy.inactive,action:copy.action,help:copy.help,
    canRequest:state.canRequest,
    rows:f?Object.freeze([
      Object.freeze([copy.scope,f.workspaceId]),Object.freeze([copy.epoch,f.workspaceEpoch]),
      Object.freeze([copy.revision,String(f.revision)]),Object.freeze([["pending","unknown","restart-required"].includes(state.phase)?copy.priorSchema:copy.schema,"v"+f.schemaVersion]),
      Object.freeze([copy.unresolved,String(f.unresolvedRuns)])
    ]):Object.freeze([])
  });
}

/** Optional future native integration can render this existing Pixh-style
 * card, supply one explicit request handler, and control its lifecycle.
 * This helper makes no calls at mount. Without a handler it cannot request.
 * Result readback/dispatch is owned exclusively by the future native adapter.
 */
export function renderStorageReview(container,review,{locale="zh",onRequest=null}={}){
  const document=container.ownerDocument;
  const make=(tag,text,className)=>{
    const el=document.createElement(tag);
    if(text!==undefined)el.textContent=text;
    if(className)el.className=className;
    return el;
  };
  const view=storageReviewPresentation(review,locale);
  const card=make("section",undefined,"settings-card");
  card.setAttribute("role","region");card.setAttribute("aria-labelledby","project-storage-review-title");
  const title=make("h2",view.title);title.id="project-storage-review-title";
  const status=make("p",view.status);status.setAttribute("role","status");status.setAttribute("aria-live","polite");
  const hint=make("p",view.hint,"section-hint");
  card.append(title,status,hint);
  if(view.rows.length){
    const details=make("dl");
    for(const [key,value] of view.rows)details.append(make("dt",key),make("dd",value));
    card.append(details);
  }
  card.append(make("p",view.inactive,"section-hint"));
  if(view.canRequest){
    card.append(make("p",view.help,"section-hint"));
    const button=make("button",view.action,"primary");button.type="button";
    button.disabled=typeof onRequest!=="function";
    button.addEventListener("click",()=>{
      if(button.disabled||typeof onRequest!=="function")return;
      const payload=review.begin();if(payload===null)return;
      button.disabled=true;
      const pending=storageReviewPresentation(review,locale);
      status.textContent=pending.status;hint.textContent=pending.hint;
      // Only the explicitly attached owner can make a native request. It
      // must call settle/fail then re-render, never auto-dispatch.
      try{
        const result=onRequest(payload);
        if(result&&typeof result.then==="function")result.catch(()=>{
          review.fail();const failed=storageReviewPresentation(review,locale);
          status.textContent=failed.status;hint.textContent=failed.hint;
        });
      }catch{
        review.fail();const failed=storageReviewPresentation(review,locale);
        status.textContent=failed.status;hint.textContent=failed.hint;
      }
    });
    card.append(button);
  }
  container.replaceChildren(card);
}
