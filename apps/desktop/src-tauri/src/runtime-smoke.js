// Private feature observer, injected into the actual embedded production
// document. No external fetch, hidden fake app, mutation retry or credentials.
(() => {
  if (window.top !== window) return;
  const questionOne = '固定合成模型问题一';
  const questionTwo = '固定合成取消问题二';
  const full = '固定合成完整回复🙂 '.repeat(300);
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
  const deadline = Date.now() + 48_000;
  let reached = 100;
  let invoke;
  const check = value => { if (!value) throw new Error('runtime proof mismatch'); };
  async function mark(code) {
    reached = code;
    await invoke('runtime_smoke_diagnostic', {code, failed:false});
  }
  async function poll(predicate) {
    while (Date.now() < deadline) {
      // Only read-only retries: native CAS snapshot may race actual commit.
      let value;
      try { value = await invoke('runtime_smoke_status', {}); }
      catch { await sleep(100); continue; }
      if (predicate(value)) return value;
      await sleep(100);
    }
    throw new Error('runtime proof timed out');
  }
  async function observe() {
    while (Date.now() < deadline) {
      const candidate = window.__TAURI__?.core?.invoke;
      if (typeof candidate === 'function' &&
          document.readyState !== 'loading' &&
          document.querySelector('#transcript-form') &&
          document.querySelector('#main')) {
        invoke = candidate;
        break;
      }
      await sleep(100);
    }
    check(typeof invoke === 'function');
    check(document.title === 'Pixh');
    await mark(100);
    const initial = await poll(s => s.revision === 2);
    check(initial.runtime === true && initial.model === 'fixture-model' &&
      initial.posts === 0 && initial.messages.length === 0 && initial.first === null && initial.second === null);
    await mark(101);
    // Exactly one send command for each fixed scenario; never reissue on a
    // stale/unknown acknowledgement.
    const first = await invoke('runtime_smoke_send', {scenario:1,expectedRevision:2,text:questionOne});
    check(first.userMessageId === '3' && first.runId === '1' && first.revision === 4);
    await mark(102);
    const completed = await poll(s => s.revision === 5);
    // Failure-only markers distinguish poll timeout, fixture count, first
    // durable result, transcript metadata and exact synthetic text without
    // another IPC call on the successful path.
    reached = 109;
    check(completed.posts === 1);
    reached = 110;
    check(completed.first.runId === '1' &&
      completed.first.phase === 'closed' && completed.first.resultId === '5' &&
      completed.first.termination === null && !completed.first.cancelRequested);
    reached = 111;
    check(completed.messages.length === 2 && completed.messages[0].id === '3' &&
      completed.messages[0].role === 'user' &&
      completed.messages[1].id === '5' && completed.messages[1].role === 'assistant' &&
      completed.messages[1].replyTo === '3');
    reached = 112;
    check(completed.messages[0].text === questionOne && completed.messages[1].text === full);
    await mark(103);
    const second = await invoke('runtime_smoke_send', {scenario:2,expectedRevision:5,text:questionTwo});
    check(second.userMessageId === '6' && second.runId === '2' && second.revision === 7);
    await mark(104);
    // Cancellation is explicitly after native fixture observed the actual
    // second POST, not a renderer boolean or optimistic local task row.
    const active = await poll(s => s.revision === 7 && s.posts === 2);
    check(active.second.runId === '2' && active.second.phase === 'dispatch-uncertain' &&
      !active.second.cancelRequested && active.second.resultId === null);
    await mark(105);
    const cancelled = await invoke('runtime_smoke_cancel', {expectedRevision:7,runId:'2'});
    check(cancelled.runId === '2' && cancelled.revision === 8);
    await mark(106);
    const ended = await poll(s => s.revision === 9);
    check(ended.posts === 2 && ended.second.phase === 'closed' &&
      ended.second.cancelRequested && ended.second.termination === 'remote-outcome-unknown' &&
      ended.second.resultId === null && ended.messages.length === 3 &&
      ended.messages[2].id === '6' && ended.messages[2].role === 'user' &&
      ended.messages[2].text === questionTwo);
    await mark(107);
    // Native rechecks its actual store, provider receipts and listener; no
    // client booleans can settle the proof. Window closes only on success.
    await invoke('runtime_smoke_finish', {});
    reached = 108;
  }
  void observe().catch(async () => {
    if (typeof invoke === 'function') {
      try { await invoke('runtime_smoke_diagnostic',{code:reached,failed:true}); } catch {}
    }
    // Native watchdog fails the isolated executable; never fake success.
  });
})();
