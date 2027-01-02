//! Fixed synthetic test peer; not part of shipped runtime.
#[cfg(target_os = "linux")]
use std::io::Write;
use std::{io, process::ExitCode};
fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let _ = args.next();
    let mode = args.next();
    if args.next().is_some() {
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "linux")]
    if let Some(mode) = mode.as_deref() {
        use std::time::Duration;
        match mode.to_str() {
            Some("--qa-blocked-peer") => {
                std::thread::sleep(Duration::from_secs(30));
                return ExitCode::SUCCESS;
            }
            Some("--qa-malformed-peer") => {
                // Valid framing, malformed JSON; actual owner must latch
                // terminal failure rather than silently discard.
                let _ = io::stdout().write_all(b"Content-Length: 1\r\n\r\n{");
                return ExitCode::SUCCESS;
            }
            Some("--qa-flood-peer") => {
                // Exact bounded frames, more than aggregate queue budget.
                // Never reads stdin: tests bidirectional nonblocking path.
                let body = format!(
                    r#"{{"jsonrpc":"2.0","method":"qa/flood","params":{{"data":"{}"}}}}"#,
                    "x".repeat(3 * 1024 * 1024)
                );
                let frame = language_service::encode(&body).unwrap();
                for _ in 0..6 {
                    if io::stdout().write_all(&frame).is_err() {
                        return ExitCode::SUCCESS;
                    }
                }
                std::thread::sleep(Duration::from_secs(30));
                return ExitCode::SUCCESS;
            }
            Some("--qa-inherited-stdout") => return inherited_stdout_fixture(),
            Some("--qa-reviewed-owner") => return reviewed_owner_fixture(false),
            Some("--qa-reviewed-owner-block") => return reviewed_owner_fixture(true),
            _ => return ExitCode::FAILURE,
        }
    }
    if mode.is_some() {
        return ExitCode::FAILURE;
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    if language_service::synthetic_stdio::run(stdin.lock(), stdout.lock()).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// Deliberately exercise the actual group cleanup of a still-live
// descendant after its leader exits. This private synthetic fixture is
// never shipped; its parent LspClient owns the process-group termination.
#[cfg(target_os = "linux")]
#[allow(clippy::zombie_processes)] // intentional leader exit, exact owned test group
fn inherited_stdout_fixture() -> ExitCode {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().unwrap();
    let child = Command::new(exe)
        .arg("--qa-blocked-peer")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::fs::write("qa-descendant-pid", child.id().to_string()).unwrap();
    drop(child);
    ExitCode::SUCCESS
}

// Separate trusted-owner fixture validates actual cwd/argv/env and receives
// exactly one reviewed document/query. Never built into the desktop.
#[cfg(target_os = "linux")]
fn reviewed_owner_fixture(block: bool) -> ExitCode {
    use serde_json::{json, Value};
    use std::io::Read;
    if std::env::vars_os().next().is_some() {
        return ExitCode::FAILURE;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return ExitCode::FAILURE;
    };
    if cwd.file_name().and_then(|n| n.to_str()) != Some("fixture project") {
        return ExitCode::FAILURE;
    }
    if std::fs::write("fixture-started", b"started").is_err() {
        return ExitCode::FAILURE;
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut decoder = language_service::Decoder::new();
    let mut step = 0;
    let mut buf = [0u8; 8192];
    let mut expected_uri = String::new();
    loop {
        let Ok(n) = input.read(&mut buf) else {
            return ExitCode::FAILURE;
        };
        if n == 0 {
            return ExitCode::FAILURE;
        }
        let mut frames = Vec::new();
        if decoder
            .push(&buf[..n], |s| frames.push(s.to_owned()))
            .is_err()
        {
            return ExitCode::FAILURE;
        }
        for frame in frames {
            let Ok(msg) = serde_json::from_str::<Value>(&frame) else {
                return ExitCode::FAILURE;
            };
            let result = match step {
                0 if msg["method"] == "initialize"
                    && msg["id"] == 1
                    && msg["params"]["rootUri"]
                        .as_str()
                        .is_some_and(|s| s.ends_with("/fixture%20project")) =>
                {
                    expected_uri =
                        format!("{}/note.rs", msg["params"]["rootUri"].as_str().unwrap());
                    Some(
                        json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":1,"hoverProvider":true}}),
                    )
                }
                1 if msg["method"] == "initialized" => None,
                2 if msg["method"] == "textDocument/didOpen"
                    && msg["params"]["textDocument"]["uri"] == expected_uri
                    && msg["params"]["textDocument"]["text"] == "let x = 1;" =>
                {
                    None
                }
                3 if msg["method"] == "textDocument/hover"
                    && msg["id"] == 2
                    && msg["params"]["textDocument"]["uri"] == expected_uri
                    && msg["params"]["position"] == json!({"line":0,"character":4}) =>
                {
                    if block {
                        if std::fs::write("fixture-hover-received", b"hover-received").is_err() {
                            return ExitCode::FAILURE;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(30));
                    }
                    Some(json!({"contents":{"kind":"plaintext","value":"fixture trusted hover"}}))
                }
                4 if msg["method"] == "shutdown" && msg["id"] == 3 => Some(Value::Null),
                5 if msg["method"] == "exit" => return ExitCode::SUCCESS,
                _ => return ExitCode::FAILURE,
            };
            step += 1;
            if let Some(result) = result {
                let wire = json!({"jsonrpc":"2.0","id":msg["id"],"result":result}).to_string();
                let frame = language_service::encode(&wire).unwrap();
                if output
                    .write_all(&frame)
                    .and_then(|_| output.flush())
                    .is_err()
                {
                    return ExitCode::FAILURE;
                }
            }
        }
    }
}
