#![cfg(feature = "native-worker")]

use pixh_provider::{
    profile::{AuthenticationMode, ProviderProfile},
    transport::{Timeouts, Transport},
};
use pixh_runtime::team_pool::{
    DEFAULT_TEAM_CONCURRENCY, TeamExecutionPool, TeamPoolConfig, TeamPoolSnapshot, TeamTaskSpec,
    TeamTaskState,
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn read_http_request(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            return String::from_utf8_lossy(&buf).into_owned();
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let headers = String::from_utf8_lossy(&buf[..header_end]).to_ascii_lowercase();
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8_lossy(&buf[header_end..]).into_owned()
}

fn send_sse_reply(stream: &mut TcpStream, text: &str, prompt_tokens: u64, completion_tokens: u64) {
    let total = prompt_tokens + completion_tokens;
    let body = format!(
        concat!(
            "data: {{\"id\":\"chatcmpl-test\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"{}\"}},\"finish_reason\":null}}]}}\n\n",
            "data: {{\"id\":\"chatcmpl-test\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{{\"prompt_tokens\":{},\"completion_tokens\":{},\"total_tokens\":{}}}}}\n\n",
            "data: [DONE]\n\n"
        ),
        text, prompt_tokens, completion_tokens, total
    );
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn send_error_reply(stream: &mut TcpStream, status: u16, msg: &str) {
    let resp = format!(
        "HTTP/1.1 {status} Error\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{msg}",
        msg.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn test_transport() -> Transport {
    Transport::new(Timeouts {
        connect: Duration::from_secs(2),
        idle: Duration::from_secs(10),
        overall: Duration::from_secs(15),
    })
    .unwrap()
}

fn test_profile(port: u16, path: &str) -> Arc<ProviderProfile> {
    Arc::new(
        ProviderProfile::loopback_http(
            &format!("http://127.0.0.1:{port}{path}"),
            AuthenticationMode::Anonymous,
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn six_way_parallel_barrier_dependencies_review_and_summary() {
    assert_eq!(DEFAULT_TEAM_CONCURRENCY, 6);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let barrier = Arc::new(Barrier::new(6));
    let all_six_arrived = Arc::new(AtomicBool::new(false));
    let task8_seen = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    listener.set_nonblocking(true).unwrap();

    let server_barrier = barrier.clone();
    let server_arrived = all_six_arrived.clone();
    let server_task8 = task8_seen.clone();
    let server_stop = stop.clone();

    let server = thread::spawn(move || {
        let mut workers = Vec::new();
        while !server_stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let b = server_barrier.clone();
                    let arrived = server_arrived.clone();
                    let t8 = server_task8.clone();
                    workers.push(thread::spawn(move || {
                        let body = read_http_request(&mut stream);
                        if body.contains("PARALLEL_TASK_") {
                            let tag = (1..=6)
                                .find(|i| body.contains(&format!("PARALLEL_TASK_{i}")))
                                .unwrap_or(0);
                            // Mathematically proves all 6 HTTP connections are open concurrently.
                            let res = b.wait();
                            if res.is_leader() {
                                arrived.store(true, Ordering::SeqCst);
                            }
                            send_sse_reply(&mut stream, &format!("result-{tag}"), 10 + tag, 5);
                        } else if body.contains("DEPENDENT_TASK_7") {
                            send_sse_reply(&mut stream, "result-7-combined", 20, 8);
                        } else if body.contains("DEPENDENT_TASK_8") {
                            t8.store(true, Ordering::SeqCst);
                            send_sse_reply(&mut stream, "should-not-run", 1, 1);
                        } else {
                            send_error_reply(&mut stream, 400, "unexpected");
                        }
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let pool = TeamExecutionPool::new(TeamPoolConfig::default(), test_transport()).unwrap();
    let profile = test_profile(port, "/v1/chat/completions");

    // 3 distinct agent members sharing the 6-way parallel pool.
    for i in 1..=6u64 {
        let member = ((i - 1) % 3) + 1;
        let state = pool
            .submit(TeamTaskSpec::new(
                i,
                member,
                format!("Parallel {i}"),
                format!("PARALLEL_TASK_{i}"),
                "fixture-model",
                vec![],
                None,
                profile.clone(),
            ))
            .unwrap();
        assert_eq!(state, TeamTaskState::Runnable);
    }

    // Downstream tasks submitted while upstream tasks are in flight.
    let s7 = pool
        .submit(TeamTaskSpec::new(
            7,
            1,
            "Depends on 1 and 2",
            "DEPENDENT_TASK_7",
            "fixture-model",
            vec![1, 2],
            None,
            profile.clone(),
        ))
        .unwrap();
    let s8 = pool
        .submit(TeamTaskSpec::new(
            8,
            2,
            "Depends on rejected 3",
            "DEPENDENT_TASK_8",
            "fixture-model",
            vec![3],
            None,
            profile.clone(),
        ))
        .unwrap();
    assert_eq!(s7, TeamTaskState::WaitingDependency);
    assert_eq!(s8, TeamTaskState::WaitingDependency);

    // Wait for all 6 parallel tasks to reach PendingReview after passing Barrier(6).
    for i in 1..=6u64 {
        let rec = pool
            .wait_for_state(
                i,
                |s| s == TeamTaskState::PendingReview,
                Duration::from_secs(6),
            )
            .await
            .unwrap();
        assert_eq!(rec.output.as_deref(), Some(format!("result-{i}").as_str()));
        assert_eq!(rec.usage.as_ref().map(|u| u.total_tokens), Some(15 + i));
    }
    assert!(all_six_arrived.load(Ordering::SeqCst));

    // Task 7 and Task 8 must STILL wait because no upstream task has been accepted yet.
    assert_eq!(
        pool.record(7).unwrap().state,
        TeamTaskState::WaitingDependency
    );
    assert_eq!(
        pool.record(8).unwrap().state,
        TeamTaskState::WaitingDependency
    );

    // Accept task 1 only -> task 7 still waits for task 2.
    assert_eq!(pool.review_task(1, true).unwrap(), TeamTaskState::Completed);
    assert_eq!(
        pool.record(7).unwrap().state,
        TeamTaskState::WaitingDependency
    );

    // Reject task 3 -> task 8 stays blocked forever.
    assert_eq!(pool.review_task(3, false).unwrap(), TeamTaskState::Failed);
    assert_eq!(
        pool.record(8).unwrap().state,
        TeamTaskState::WaitingDependency
    );

    // Accept task 2 -> unlocks task 7 immediately.
    assert_eq!(pool.review_task(2, true).unwrap(), TeamTaskState::Completed);
    let rec7 = pool
        .wait_for_state(
            7,
            |s| s == TeamTaskState::PendingReview,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(rec7.output.as_deref(), Some("result-7-combined"));
    assert_eq!(pool.review_task(7, true).unwrap(), TeamTaskState::Completed);

    // Accept 4, 5, 6 and verify summary omits rejected task 3 and unrun task 8.
    for i in [4u64, 5, 6] {
        assert_eq!(pool.review_task(i, true).unwrap(), TeamTaskState::Completed);
    }
    assert!(!task8_seen.load(Ordering::SeqCst));
    assert_eq!(
        pool.record(8).unwrap().state,
        TeamTaskState::WaitingDependency
    );

    let summary = pool.aggregate_completed_results();
    let ids: Vec<u64> = summary.completed_tasks.iter().map(|t| t.task_id).collect();
    assert_eq!(ids, vec![1, 2, 4, 5, 6, 7]);
    assert!(summary.summary_text.contains("result-7-combined"));
    assert!(!summary.summary_text.contains("result-3"));

    // Snapshot & restore round-trip check.
    let snap = pool.snapshot();
    let json = snap.to_json();
    let parsed = TeamPoolSnapshot::from_json(&json).unwrap();
    assert_eq!(parsed, snap);

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
}

#[tokio::test]
async fn cancel_failure_write_lock_and_crash_unknown_recovery() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let lock_in_flight = Arc::new(AtomicUsize::new(0));
    let lock_max_overlap = Arc::new(AtomicUsize::new(0));
    let slow_started = Arc::new(AtomicBool::new(false));
    listener.set_nonblocking(true).unwrap();

    let s_stop = stop.clone();
    let s_inflight = lock_in_flight.clone();
    let s_max = lock_max_overlap.clone();
    let s_slow = slow_started.clone();

    let server = thread::spawn(move || {
        let mut workers = Vec::new();
        while !s_stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let inflight = s_inflight.clone();
                    let max_o = s_max.clone();
                    let slow = s_slow.clone();
                    let stopped = s_stop.clone();
                    workers.push(thread::spawn(move || {
                        let body = read_http_request(&mut stream);
                        if body.contains("FAIL_500") {
                            send_error_reply(&mut stream, 500, "boom");
                        } else if body.contains("SLOW_CANCEL") {
                            slow.store(true, Ordering::SeqCst);
                            let partial = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(partial.as_bytes());
                            let _ = stream.flush();
                            let start = Instant::now();
                            while !stopped.load(Ordering::Relaxed)
                                && start.elapsed() < Duration::from_secs(4)
                            {
                                thread::sleep(Duration::from_millis(25));
                            }
                        } else if body.contains("LOCKED_WRITE_") {
                            let cur = inflight.fetch_add(1, Ordering::SeqCst) + 1;
                            let _ = max_o.fetch_max(cur, Ordering::SeqCst);
                            thread::sleep(Duration::from_millis(120));
                            send_sse_reply(&mut stream, "locked-ok", 4, 2);
                            inflight.fetch_sub(1, Ordering::SeqCst);
                        } else {
                            send_sse_reply(&mut stream, "fast-ok", 3, 2);
                        }
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let pool = TeamExecutionPool::new(TeamPoolConfig::default(), test_transport()).unwrap();
    let profile = test_profile(port, "/v1/chat/completions");

    // 1. An HTTP 500 is a remote outcome unknown (never Completed).
    pool.submit(TeamTaskSpec::new(
        10,
        1,
        "Failing task",
        "FAIL_500",
        "fixture-model",
        vec![],
        None,
        profile.clone(),
    ))
    .unwrap();
    let failed = pool
        .wait_for_state(10, |s| s == TeamTaskState::Unknown, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or("")
            .contains("HttpStatus(500)")
    );
    assert!(pool.review_task(10, true).is_err());

    // 2. Mid-flight cancel cancels only task 11 while sibling task 12 finishes cleanly.
    pool.submit(TeamTaskSpec::new(
        11,
        1,
        "Cancel me",
        "SLOW_CANCEL",
        "fixture-model",
        vec![],
        None,
        profile.clone(),
    ))
    .unwrap();
    pool.submit(TeamTaskSpec::new(
        12,
        2,
        "Fast sibling",
        "FAST_OK",
        "fixture-model",
        vec![],
        None,
        profile.clone(),
    ))
    .unwrap();
    let wait_start = Instant::now();
    while !slow_started.load(Ordering::SeqCst) && wait_start.elapsed() < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(slow_started.load(Ordering::SeqCst));

    // Capture a crash snapshot while task 11 is Running!
    let crash_snap = pool.snapshot();
    assert_eq!(
        crash_snap
            .tasks
            .iter()
            .find(|t| t.task_id == 11)
            .unwrap()
            .state,
        TeamTaskState::Running
    );

    pool.cancel_task(11).unwrap();
    let canceled = pool
        .wait_for_state(11, |s| s == TeamTaskState::Unknown, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(canceled.output.is_none());
    assert!(pool.review_task(11, true).is_err());
    let sibling = pool
        .wait_for_state(
            12,
            |s| s == TeamTaskState::PendingReview,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(sibling.output.as_deref(), Some("fast-ok"));

    // 3. Shared write_lock_key prevents concurrent overlap (max overlap == 1).
    pool.submit(TeamTaskSpec::new(
        20,
        1,
        "Writer A",
        "LOCKED_WRITE_A",
        "fixture-model",
        vec![],
        Some("file:src/main.rs".to_owned()),
        profile.clone(),
    ))
    .unwrap();
    pool.submit(TeamTaskSpec::new(
        21,
        2,
        "Writer B",
        "LOCKED_WRITE_B",
        "fixture-model",
        vec![],
        Some("file:src/main.rs".to_owned()),
        profile.clone(),
    ))
    .unwrap();
    for id in [20u64, 21] {
        pool.wait_for_state(
            id,
            |s| s == TeamTaskState::PendingReview,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    }
    assert_eq!(lock_max_overlap.load(Ordering::SeqCst), 1);

    // 4. Crash recovery transitions Running -> Unknown and does NOT auto-replay.
    let restored = TeamExecutionPool::restore_snapshot(
        TeamPoolConfig::default(),
        test_transport(),
        crash_snap,
    )
    .unwrap();
    let recovered = restored.record(11).unwrap();
    assert_eq!(recovered.state, TeamTaskState::Unknown);
    assert!(
        recovered
            .error
            .as_deref()
            .unwrap_or("")
            .contains("not replayed")
    );
    // Restored record snapshots cannot become dependency/send authority.
    assert!(
        restored
            .submit(TeamTaskSpec::new(
                99,
                1,
                "New",
                "New",
                "fixture-model",
                vec![],
                None,
                profile.clone()
            ))
            .is_err()
    );
    assert!(restored.review_task(12, true).is_err());

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
}

#[tokio::test]
async fn outstanding_dependency_capacity_and_read_only_restore_are_bounded() {
    use pixh_runtime::team_pool::TeamPoolError;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let profile = test_profile(
        listener.local_addr().unwrap().port(),
        "/v1/chat/completions",
    );
    let config = TeamPoolConfig {
        max_concurrency: 1,
        max_queue: 2,
        ..TeamPoolConfig::default()
    };
    let pool = TeamExecutionPool::new(config, test_transport()).unwrap();
    let spec = |id, deps| {
        TeamTaskSpec::new(
            id,
            1,
            "Blocked",
            "Never send",
            "fixture-model",
            deps,
            None,
            profile.clone(),
        )
    };
    assert_eq!(
        pool.submit(spec(1, vec![100])).unwrap(),
        TeamTaskState::WaitingDependency
    );
    assert_eq!(
        pool.submit(spec(2, vec![101])).unwrap(),
        TeamTaskState::WaitingDependency
    );
    assert_eq!(
        pool.submit(spec(3, vec![102])),
        Err(TeamPoolError::QueueFull)
    );
    pool.cancel_task(1).unwrap();
    assert_eq!(pool.record(1).unwrap().state, TeamTaskState::Canceled);
    pool.submit(spec(3, vec![102])).unwrap();
    let mut snapshot = pool.snapshot();
    snapshot.tasks.push(snapshot.tasks[0].clone());
    assert!(matches!(
        TeamExecutionPool::restore_snapshot(config, test_transport(), snapshot),
        Err(TeamPoolError::InvalidSnapshot)
    ));
    let mut snapshot = pool.snapshot();
    snapshot.tasks[0].state = TeamTaskState::Completed;
    snapshot.tasks[0].review_accepted = Some(true);
    // Fabricated accepted result without output is refused.
    assert!(TeamPoolSnapshot::from_json(&snapshot.to_json()).is_err());
    snapshot.tasks[0].output = Some("synthetic forged output".into());
    let restored = TeamExecutionPool::restore_snapshot(config, test_transport(), snapshot).unwrap();
    // Even internally well-shaped display records never authorize a live POST or summary.
    assert!(
        restored
            .aggregate_completed_results()
            .completed_tasks
            .is_empty()
    );
    assert_eq!(
        restored.submit(spec(5, vec![1])),
        Err(TeamPoolError::InvalidTransition)
    );
    listener.set_nonblocking(true).unwrap();
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn truncated_empty_and_foreign_choice_never_become_reviewable() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let profile = test_profile(
        listener.local_addr().unwrap().port(),
        "/v1/chat/completions",
    );
    let server = thread::spawn(move || {
        for (text, choice, finish) in [
            ("partial", 0, "length"),
            ("", 0, "stop"),
            ("foreign", 1, "stop"),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let _ = read_http_request(&mut stream);
            let chunk = serde_json::json!({"id":"chatcmpl-test","object":"chat.completion.chunk","choices":[{"index":choice,"delta":{"role":"assistant","content":text},"finish_reason":null}]});
            let end = serde_json::json!({"id":"chatcmpl-test","object":"chat.completion.chunk","choices":[{"index":choice,"delta":{},"finish_reason":finish}]});
            let body = format!("data: {chunk}\n\ndata: {end}\n\ndata: [DONE]\n\n");
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    let pool = TeamExecutionPool::new(TeamPoolConfig::default(), test_transport()).unwrap();
    for id in 1..=3 {
        pool.submit(TeamTaskSpec::new(
            id,
            1,
            "Malformed",
            "Synthetic request",
            "fixture-model",
            vec![],
            None,
            profile.clone(),
        ))
        .unwrap();
        let result = pool
            .wait_for_state(id, |state| state.is_terminal(), Duration::from_secs(5))
            .await
            .unwrap();
        assert!(matches!(
            result.state,
            TeamTaskState::Failed | TeamTaskState::Unknown
        ));
        assert!(result.output.is_none());
        assert!(pool.review_task(id, true).is_err());
    }
    server.join().unwrap();
}
