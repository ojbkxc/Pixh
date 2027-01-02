import test from "node:test";
import assert from "node:assert/strict";
import {createStorageReview,validateStorageReviewFacts,storageReviewPresentation,renderStorageReview} from "./project-storage-review.mjs";
const scope={workspaceId:"4",workspaceEpoch:"7",revision:13};
const flags={runtimeEnabled:false,teamEnabled:false,executionEnabled:false,projectExecutionEnabled:false};
const candidate={schema:1,mode:"v5-candidate",...scope,schemaVersion:5,projectStorage:false,predecessorVerified:false,readOnly:false,migrationEnabled:true,unresolvedRuns:0,...flags};
const readonly5={...candidate,mode:"readonly",readOnly:true,migrationEnabled:false};
const readonly7={...readonly5,schemaVersion:7,projectStorage:true,predecessorVerified:true};
const denied={status:"denied",...scope,fromSchema:5,toSchema:7};
const committed={status:"restart-readonly",...scope,schemaVersion:7,projectStorage:true,predecessorVerified:true,reopenRequired:true,...flags};

test("exact native v5 candidate eligibility is not inferred from schema",()=>{
  const review=createStorageReview(candidate);
  assert.equal(review.snapshot().phase,"ready");
  assert.deepEqual(review.begin(),{workspaceId:"4",workspaceEpoch:"7",expectedRevision:13});
  assert.equal(review.begin(),null);
  for(const wrong of [
    {...candidate,migrationEnabled:false},{...candidate,unresolvedRuns:1},{...candidate,runtimeEnabled:true},
    {...candidate,teamEnabled:true},{...candidate,executionEnabled:true},{...candidate,projectExecutionEnabled:true},
    {...candidate,readOnly:true},{...candidate,predecessorVerified:true},{...candidate,schema:2},
    {...candidate,workspaceId:"04"},{...candidate,workspaceEpoch:"18446744073709551616"},
    {...candidate,revision:0},{...candidate,revision:Number.MAX_SAFE_INTEGER+1},
    {...candidate,allow:true},{...candidate,authorization:"not-renderer-authority"}
  ]){
    assert.throws(()=>validateStorageReviewFacts(wrong));
    const blocked=createStorageReview(wrong);
    assert.equal(blocked.snapshot().phase,"blocked");
    assert.equal(blocked.begin(),null);
  }
});

test("v7 and v5 read-only claims require exact native predecessor and flags",()=>{
  const old=createStorageReview(readonly5),modern=createStorageReview({...readonly7,unresolvedRuns:2});
  assert.equal(old.snapshot().phase,"readonly-v5");
  assert.equal(modern.snapshot().phase,"verified-readonly");
  for(const view of [old,modern])assert.equal(view.begin(),null);
  for(const wrong of [{...readonly7,readOnly:false},{...readonly7,predecessorVerified:false},
    {...readonly7,migrationEnabled:true},{...readonly7,projectStorage:false},{...readonly7,mode:"v5-candidate"}]){
    assert.equal(createStorageReview(wrong).snapshot().phase,"blocked");
  }
  const english=storageReviewPresentation(modern,"en");
  assert.match(english.status,/v7.*read-only/);
  assert.equal(english.canRequest,false);
  assert.equal(english.rows.at(-1)[1],"2");
});

test("denial needs exact unchanged native readback and never replays",()=>{
  const review=createStorageReview(candidate);review.begin();
  assert.equal(review.settle(denied,candidate).phase,"denied");
  assert.equal(review.begin(),null);
  assert.equal(review.settle(committed).phase,"denied");
  for(const fresh of [null,{...candidate,revision:14},{...candidate,workspaceEpoch:"8"},readonly7]){
    const r=createStorageReview(candidate);r.begin();
    assert.equal(r.settle(denied,fresh).phase,"unknown");
    assert.equal(r.begin(),null);
  }
});

test("restart-required is a verified commit receipt, not reopened or usable",()=>{
  const review=createStorageReview(candidate);
  assert.equal(review.settle(committed).phase,"ready"); // no prior request; no state transition
  review.begin();
  assert.equal(review.settle(committed).phase,"restart-required");
  const copy=storageReviewPresentation(review,"en");
  assert.match(copy.status,/commit receipt/);
  assert.match(copy.hint,/not yet been verified/);
  assert.match(copy.rows[3][0],/before request/);
  assert.equal(copy.rows[3][1],"v5");
  assert.equal(review.begin(),null);
  for(const wrong of [null,{...committed,scope:null},{...committed,revision:14},
    {...committed,schemaVersion:5},{...committed,predecessorVerified:false},{...committed,reopenRequired:false},
    {...committed,teamEnabled:true},{...committed,projectExecutionEnabled:true},
    {status:"unknown-restart-readonly"},{status:"success"}]){
    const r=createStorageReview(candidate);r.begin();
    assert.equal(r.settle(wrong).phase,"unknown");
    assert.equal(r.settle(committed).phase,"unknown");
    assert.equal(r.begin(),null);
  }
  const lost=createStorageReview(candidate);lost.begin();lost.fail();
  assert.equal(lost.settle(committed).phase,"unknown");
});

test("Chinese and English copies avoid active runtime or fake release claims",()=>{
  const r=createStorageReview(candidate);
  assert.match(storageReviewPresentation(r,"zh").title,/项目存储/);
  assert.match(storageReviewPresentation(r,"zh").help,/重新打开/);
  assert.match(storageReviewPresentation(r,"en").help,/same app/);
  assert.throws(()=>storageReviewPresentation(r,"__proto__"));
  assert.throws(()=>storageReviewPresentation({snapshot:()=>({phase:"verified-readonly",canRequest:true})},"zh"));
  assert.equal(createStorageReview(null).snapshot().phase,"blocked");
  assert.match(storageReviewPresentation(createStorageReview(null),"en").inactive,/does not enable/);
});

function fakeDOM(){
  const make=tag=>({tag,attrs:{},children:[],handlers:{},disabled:false,
    setAttribute(k,v){this.attrs[k]=v;},append(...children){this.children.push(...children);},
    addEventListener(k,fn){this.handlers[k]=fn;}});
  const root={ownerDocument:{createElement:make},replaceChildren(...children){this.children=children;}};
  return root;
}
test("dormant semantic card never invokes on mount, missing owner disables request",()=>{
  const root=fakeDOM(),review=createStorageReview(candidate);
  renderStorageReview(root,review);
  const card=root.children[0],button=card.children.find(x=>x.tag==="button");
  assert.equal(card.attrs.role,"region");
  assert.equal(card.children[1].attrs.role,"status");
  assert.equal(card.children[1].attrs["aria-live"],"polite");
  assert.equal(button.disabled,true);
  button.handlers.click();
  assert.equal(review.snapshot().phase,"ready");
  let calls=0;
  renderStorageReview(root,review,{locale:"en",onRequest(payload){
    calls++;assert.deepEqual(payload,{workspaceId:"4",workspaceEpoch:"7",expectedRevision:13});
  }});
  assert.equal(calls,0);
  const enabled=root.children[0].children.find(x=>x.tag==="button");
  enabled.handlers.click();enabled.handlers.click();
  assert.equal(calls,1);
  assert.equal(review.snapshot().phase,"pending");
  assert.equal(enabled.disabled,true);
  review.fail();
  renderStorageReview(root,review,{onRequest:()=>{throw Error("must not call")}});
  assert.equal(root.children[0].children.some(x=>x.tag==="button"),false);
  renderStorageReview(root,createStorageReview(readonly7),{onRequest:()=>{throw Error("must not call")}});
  assert.equal(root.children[0].children.some(x=>x.tag==="button"),false);
});
