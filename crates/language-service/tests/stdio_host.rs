#![cfg(feature = "synthetic-stdio")]

use language_service::stdio_host::{HostError, LspClient, LspServerSpec};
#[cfg(target_os = "linux")]
use language_service::{
    documents::PositionEncoding,
    lifecycle::Phase,
    synthetic_stdio::{OPEN_TEXT, URI},
};
use std::path::PathBuf;
use std::time::Duration;

fn fixture_spec(timeout: Duration) -> LspServerSpec {
    LspServerSpec {
        program: PathBuf::from(env!("CARGO_BIN_EXE_language-service-stdio-fixture")),
        args: Vec::new(),
        cwd: std::env::temp_dir(),
        env_allowlist: Vec::new(),
        request_timeout: timeout,
    }
}

#[cfg(target_os = "linux")]
#[test]
fn real_stdio_host_full_lifecycle_and_diagnostics() {
    let mut client =
        LspClient::spawn(fixture_spec(Duration::from_secs(5))).expect("spawn LSP fixture");
    assert!(client.is_alive());
    assert_eq!(client.phase(), Phase::New);

    let init_params = r#"{"processId":null,"rootUri":null,"capabilities":{"general":{"positionEncodings":["utf-16"]},"textDocument":{"documentSymbol":{"hierarchicalDocumentSymbolSupport":true}}}}"#;
    let init_result = client
        .initialize_raw(init_params)
        .expect("initialize handshake");
    assert_eq!(init_result["capabilities"]["positionEncoding"], "utf-16");
    assert_eq!(init_result["capabilities"]["hoverProvider"], true);
    assert_eq!(client.negotiated_encoding(), Some(PositionEncoding::Utf16));
    assert_eq!(client.phase(), Phase::AwaitInitialized);

    client.send_initialized().expect("send initialized");
    assert_eq!(client.phase(), Phase::Ready);

    client
        .did_open(URI, "fixture", 1, OPEN_TEXT)
        .expect("didOpen");

    let changes = r#"[{"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"rangeLength":2,"text":"界"},{"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":3}},"rangeLength":1,"text":"X"}]"#;
    client.did_change_raw(URI, 2, changes).expect("didChange");

    // Hover (id 2), definition (id 3), documentSymbol (id 4).
    let hover = client
        .request_raw(
            "textDocument/hover",
            Some(r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#),
        )
        .expect("hover query");
    assert_eq!(hover["contents"]["kind"], "plaintext");
    assert_eq!(hover["contents"]["value"], "fixture hover");

    // Diagnostics emitted after didOpen and didChange are buffered in FIFO order.
    let diags = client.take_diagnostics();
    assert_eq!(diags.len(), 2);
    assert_eq!(diags[0].uri, URI);
    assert_eq!(diags[0].version, Some(1));
    assert_eq!(diags[0].diagnostics[0]["message"], "fixture initial");
    assert_eq!(diags[1].uri, URI);
    assert_eq!(diags[1].version, Some(2));
    assert_eq!(diags[1].diagnostics[0]["message"], "fixture changed");
    assert_eq!(diags[1].diagnostics[1]["message"], "fixture cross CRLF");
    assert!(client.take_diagnostics().is_empty());

    let definition = client
        .request_raw(
            "textDocument/definition",
            Some(r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#),
        )
        .expect("definition query");
    assert_eq!(definition["uri"], URI);
    assert_eq!(definition["range"]["start"]["character"], 1);
    assert_eq!(definition["range"]["end"]["character"], 2);

    let symbols = client
        .request_raw(
            "textDocument/documentSymbol",
            Some(r#"{"textDocument":{"uri":"fixture:///note.rs"}}"#),
        )
        .expect("documentSymbol query");
    assert_eq!(symbols[0]["name"], "fixture parent");
    assert_eq!(symbols[0]["children"][0]["name"], "fixture child");

    // Complete the remaining exact fixture steps (ids 5..=15) before shutdown.
    let remaining: &[(&str, &str)] = &[
        (
            "textDocument/references",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1},"context":{"includeDeclaration":true}}"#,
        ),
        (
            "textDocument/declaration",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#,
        ),
        (
            "textDocument/typeDefinition",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#,
        ),
        (
            "textDocument/implementation",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#,
        ),
        (
            "textDocument/documentHighlight",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#,
        ),
        (
            "textDocument/diagnostic",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"identifier":"fixture-pull"}"#,
        ),
        (
            "textDocument/prepareCallHierarchy",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#,
        ),
        (
            "textDocument/prepareRename",
            r#"{"textDocument":{"uri":"fixture:///note.rs"},"position":{"line":0,"character":1}}"#,
        ),
        (
            "textDocument/foldingRange",
            r#"{"textDocument":{"uri":"fixture:///note.rs"}}"#,
        ),
        (
            "callHierarchy/incomingCalls",
            r#"{"item":{"name":"fixture_fn","kind":12,"detail":"fn()","uri":"fixture:///note.rs","range":{"start":{"line":0,"character":0},"end":{"line":1,"character":1}},"selectionRange":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},"data":{"token":1}}}"#,
        ),
        (
            "callHierarchy/outgoingCalls",
            r#"{"item":{"name":"fixture_fn","kind":12,"detail":"fn()","uri":"fixture:///note.rs","range":{"start":{"line":0,"character":0},"end":{"line":1,"character":1}},"selectionRange":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},"data":{"token":1}}}"#,
        ),
    ];
    for (method, params) in remaining {
        let value = client
            .request_raw(method, Some(params))
            .unwrap_or_else(|err| panic!("request {method} failed: {err}"));
        assert!(!value.is_null(), "unexpected null response for {method}");
    }

    let status = client.shutdown_and_exit().expect("clean shutdown and exit");
    assert!(status.success());
    assert!(!client.is_alive());
    assert!(matches!(client.shutdown_and_exit(), Err(HostError::Closed)));
}

#[cfg(target_os = "linux")]
#[test]
fn abnormal_drop_kills_and_reaps_child_without_zombie() {
    let mut client =
        LspClient::spawn(fixture_spec(Duration::from_secs(5))).expect("spawn LSP fixture");
    let pid = client.child_id();
    assert!(client.is_alive());
    drop(client);

    #[cfg(target_os = "linux")]
    {
        // `Drop` synchronously calls `kill()` + `wait()`, so `/proc/<pid>` is reaped
        // immediately (or briefly transitioning out of the kernel table).
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while proc_dir.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !proc_dir.exists(),
            "child process {pid} still exists after LspClient::drop"
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
    }
}

#[cfg(target_os = "linux")]
#[test]
fn invalid_initialize_reports_disconnect_and_reaps_child() {
    let mut client =
        LspClient::spawn(fixture_spec(Duration::from_secs(5))).expect("spawn LSP fixture");
    let result = client.initialize_raw(r#"{"processId":null,"rootUri":null,"capabilities":{}}"#);
    assert!(matches!(result, Err(HostError::Disconnected)));
    assert_eq!(client.terminal_error(), Some(&HostError::Disconnected));
    assert_eq!(client.phase(), Phase::TransportClosed);
    assert_eq!(
        client.initialize_raw("{}").unwrap_err(),
        HostError::Disconnected
    );
    // Wait briefly for OS process exit after fixture rejects unexpected frame.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while client.is_alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!client.is_alive());
}

#[cfg(target_os = "linux")]
#[test]
fn spawn_rejects_shell_and_zero_timeout() {
    let shell_spec = LspServerSpec {
        program: PathBuf::from("sh"),
        args: Vec::new(),
        cwd: std::env::temp_dir(),
        env_allowlist: Vec::new(),
        request_timeout: Duration::from_secs(1),
    };
    assert!(matches!(
        LspClient::spawn(shell_spec),
        Err(HostError::InvalidSpec(_))
    ));

    let zero_timeout = fixture_spec(Duration::ZERO);
    assert!(matches!(
        LspClient::spawn(zero_timeout),
        Err(HostError::InvalidSpec(_))
    ));
}

#[cfg(not(target_os = "linux"))]
#[test]
fn native_stdio_host_is_explicitly_unsupported() {
    assert!(matches!(
        LspClient::spawn(fixture_spec(Duration::from_secs(1))),
        Err(HostError::UnsupportedPlatform)
    ));
}

#[cfg(target_os = "linux")]
fn qa_peer(mode: &str, timeout: Duration) -> LspServerSpec {
    let mut spec = fixture_spec(timeout);
    spec.args.push(mode.to_owned());
    spec
}

#[cfg(target_os = "linux")]
#[test]
fn blocked_child_stdin_is_inside_absolute_deadline_and_terminal() {
    let mut client =
        LspClient::spawn(qa_peer("--qa-blocked-peer", Duration::from_millis(100))).unwrap();
    let start = std::time::Instant::now();
    let params = serde_json::json!({"processId":null,"rootUri":null,"capabilities":{},"initializationOptions":{"data":"x".repeat(2*1024*1024)}});
    assert_eq!(client.initialize(&params).unwrap_err(), HostError::Timeout);
    assert!(start.elapsed() < Duration::from_secs(4));
    assert_eq!(client.terminal_error(), Some(&HostError::Timeout));
    assert_eq!(client.phase(), Phase::TransportClosed);
    assert!(!client.is_alive());
}

#[cfg(target_os = "linux")]
#[test]
fn actual_flood_during_write_refuses_aggregate_buffer_budget() {
    let mut client = LspClient::spawn(qa_peer("--qa-flood-peer", Duration::from_secs(5))).unwrap();
    let start = std::time::Instant::now();
    let params = serde_json::json!({"processId":null,"rootUri":null,"capabilities":{},"initializationOptions":{"data":"x".repeat(2*1024*1024)}});
    assert_eq!(
        client.initialize(&params).unwrap_err(),
        HostError::BufferLimit
    );
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_eq!(client.terminal_error(), Some(&HostError::BufferLimit));
    assert!(!client.is_alive());
}

#[cfg(target_os = "linux")]
#[test]
fn real_diagnostics_drain_latches_invalid_frame_json() {
    let mut client =
        LspClient::spawn(qa_peer("--qa-malformed-peer", Duration::from_secs(1))).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while client.terminal_error().is_none() && std::time::Instant::now() < deadline {
        assert!(client.take_diagnostics().is_empty());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(client.terminal_error(), Some(HostError::Json(_))));
    let expected = client.terminal_error().unwrap().clone();
    assert_eq!(client.initialize_raw("{}").unwrap_err(), expected);
    assert!(!client.is_alive());
}

#[cfg(target_os = "linux")]
#[test]
fn owned_group_cleanup_does_not_wait_for_inherited_stdout() {
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let parent = std::env::temp_dir().canonicalize().unwrap();
    let root = loop {
        let candidate = parent.join(format!(
            "pixh-lsp-group-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::DirBuilder::new().mode(0o700).create(&candidate) {
            Ok(()) => break Scratch(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("scratch unavailable: {e}"),
        }
    };
    let mut spec = qa_peer("--qa-inherited-stdout", Duration::from_secs(1));
    spec.cwd = root.0.clone();
    let mut client = LspClient::spawn(spec).unwrap();
    let leader = client.child_id();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while client.is_alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!client.is_alive());
    let descendant: u32 = fs::read_to_string(root.0.join("qa-descendant-pid"))
        .unwrap()
        .parse()
        .unwrap();
    // Verify actual original process group identity before cleanup, then
    // wait for its running state to cease. Grandchildren are not our direct
    // children; their OS parent is responsible for eventual zombie reap.
    fn state(pid: u32) -> Option<(String, u32, String)> {
        let data = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let tail = data.rsplit_once(") ")?.1;
        let parts = tail.split_whitespace().collect::<Vec<_>>();
        Some((
            parts.first()?.to_string(),
            parts.get(2)?.parse().ok()?,
            parts.get(19)?.to_string(),
        ))
    }
    let (before, group, birth) = state(descendant).expect("actual descendant");
    assert_ne!(before, "Z");
    assert_eq!(group, leader);
    let start = std::time::Instant::now();
    drop(client);
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(!PathBuf::from(format!("/proc/{leader}")).exists());
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match state(descendant) {
            None => break,
            Some((phase, _, identity)) if phase == "Z" || identity != birth => break,
            _ if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5))
            }
            _ => panic!("original owned group descendant still running"),
        }
    }
}
