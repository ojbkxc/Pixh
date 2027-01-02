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
            Some("--qa-reviewed-owner") => {
                return language_service::reviewed_fixture::run_legacy(false)
            }
            Some("--qa-reviewed-owner-block") => {
                return language_service::reviewed_fixture::run_legacy(true)
            }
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
