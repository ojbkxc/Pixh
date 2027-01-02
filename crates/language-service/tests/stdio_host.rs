#![cfg(feature = "synthetic-stdio")]

use language_service::{
    documents::PositionEncoding,
    lifecycle::Phase,
    stdio_host::{HostError, LspClient, LspServerSpec},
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

#[test]
fn invalid_initialize_reports_disconnect_and_reaps_child() {
    let mut client =
        LspClient::spawn(fixture_spec(Duration::from_secs(5))).expect("spawn LSP fixture");
    let result = client.initialize_raw(r#"{"processId":null,"rootUri":null,"capabilities":{}}"#);
    assert!(matches!(result, Err(HostError::Disconnected)));
    // Wait briefly for OS process exit after fixture rejects unexpected frame.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while client.is_alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!client.is_alive());
}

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
