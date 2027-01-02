//! Explicit synthetic-only Linux peer; not a shipped language server.
use std::process::ExitCode;
fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    {
        language_service::reviewed_fixture::run_installed(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        ExitCode::FAILURE
    }
}
