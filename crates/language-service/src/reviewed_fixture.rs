//! Test-only fixed trusted LSP peers. The installed rehearsal accepts only
//! ordinary []/--stdio, never a fixture argument in the real desktop. No
//! networking, arbitrary command, real project input, or production activation.
//! A distinct 0700 synthetic project and exclusive evidence markers bind the
//! actual one process, one document and one hover; a replay refuses.
use crate::{encode, Decoder};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

const TEXT: &str = "let x = 1;";
const HOVER: &str = "fixture trusted hover";
const ROOT_NAME: &str = "fixture project";

struct InstalledRoot {
    path: PathBuf,
    held: File,
    uid: u32,
}
impl InstalledRoot {
    fn open(path: PathBuf) -> Option<Self> {
        // SAFETY: Fixed process identity queries; no credential lookup.
        let (real, uid) = unsafe { (libc::getuid(), libc::geteuid()) };
        if real != uid
            || uid == 0
            || path.file_name()?.to_str() != Some(ROOT_NAME)
            || path.canonicalize().ok()? != path
        {
            return None;
        }
        let held = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
            .ok()?;
        let root = Self { path, held, uid };
        if !root.current() {
            return None;
        }
        // Private synthetic project contains precisely the one known file.
        // No existing marker or extra file is accepted (including replay).
        let entries = fs::read_dir(&root.path)
            .ok()?
            .take(2)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if entries.len() != 1 || entries[0].file_name() != "note.rs" {
            return None;
        }
        let source = std::ffi::CString::new("note.rs").ok()?;
        // SAFETY: exact held directory and fixed single filename; O_PATH
        // permits inspection without opening a special file for reading.
        let fd = unsafe {
            libc::openat(
                root.held.as_raw_fd(),
                source.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return None;
        }
        let path_handle = unsafe { File::from_raw_fd(fd) };
        let info = path_handle.metadata().ok()?;
        if !info.is_file()
            || info.uid() != uid
            || info.mode() & 0o7777 != 0o600
            || info.nlink() != 1
            || info.size() != TEXT.len() as u64
        {
            return None;
        }
        let actual = File::open(format!("/proc/self/fd/{}", path_handle.as_raw_fd())).ok()?;
        let actual_info = actual.metadata().ok()?;
        if actual_info.dev() != info.dev() || actual_info.ino() != info.ino() {
            return None;
        }
        let mut bytes = Vec::new();
        actual
            .take(TEXT.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes != TEXT.as_bytes() || !root.current() {
            return None;
        }
        Some(root)
    }
    fn current(&self) -> bool {
        let Ok(held) = self.held.metadata() else {
            return false;
        };
        let Ok(named) = fs::symlink_metadata(&self.path) else {
            return false;
        };
        let ordinary =
            |m: &fs::Metadata| m.is_dir() && m.uid() == self.uid && m.mode() & 0o7777 == 0o700;
        ordinary(&held)
            && ordinary(&named)
            && held.dev() == named.dev()
            && held.ino() == named.ino()
    }
    fn marker(&self, name: &'static str, bytes: &[u8]) -> bool {
        if !self.current() || bytes.len() > 512 {
            return false;
        }
        let Ok(name) = std::ffi::CString::new(name) else {
            return false;
        };
        // SAFETY: live held ordinary directory, static single component
        // name, fresh exclusive regular file, no symlink follow/overwrite.
        let fd = unsafe {
            libc::openat(
                self.held.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return false;
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let valid = |m: &fs::Metadata| {
            m.is_file() && m.uid() == self.uid && m.nlink() == 1 && m.mode() & 0o7777 == 0o600
        };
        let Ok(before) = file.metadata() else {
            return false;
        };
        if !valid(&before) || before.size() != 0 {
            return false;
        }
        if file.write_all(bytes).and_then(|_| file.sync_all()).is_err() {
            return false;
        }
        let Ok(after) = file.metadata() else {
            return false;
        };
        valid(&after)
            && after.dev() == before.dev()
            && after.ino() == before.ino()
            && after.size() == bytes.len() as u64
            && self.current()
            && self.held.sync_all().is_ok()
    }
}
enum Evidence {
    Legacy,
    Installed(InstalledRoot),
}
impl Evidence {
    fn marker(&self, name: &'static str, bytes: &[u8]) -> bool {
        match self {
            Self::Installed(root) => root.marker(name, bytes),
            Self::Legacy if matches!(name, "fixture-started" | "fixture-hover-received") => {
                fs::write(name, bytes).is_ok()
            }
            Self::Legacy => true,
        }
    }
    fn installed(&self) -> bool {
        matches!(self, Self::Installed(_))
    }
}
fn root_uri(path: &Path) -> Option<String> {
    let mut uri = String::from("file://");
    // Synthetic root only: ordinary ASCII fixture paths, never arbitrary
    // native user strings. The real owner uses its normal file URI encoding.
    for b in path.to_str()?.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(b));
        } else if b == b' ' {
            uri.push_str("%20");
        } else {
            return None;
        }
    }
    Some(uri)
}
/// Preserve the previously tested legacy QA-only argument path. This wrapper
/// exists only in the synthetic-stdio crate, not in normal desktop control.
pub fn run_legacy(block: bool) -> ExitCode {
    if std::env::vars_os().next().is_some() {
        return ExitCode::FAILURE;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return ExitCode::FAILURE;
    };
    if cwd.file_name().and_then(|n| n.to_str()) != Some(ROOT_NAME) {
        return ExitCode::FAILURE;
    }
    run(Evidence::Legacy, None, block)
}
/// Separate installed-test binary, ordinary native argv only. A genuine
/// normal owner must select and approve this executable/root just like any
/// other trusted server. No fixture activation switch exists in desktop.
pub fn run_installed(block: bool) -> ExitCode {
    let mut args = std::env::args_os();
    let _ = args.next();
    let arg = match args.next().as_deref() {
        None => "none",
        Some(value) if value == "--stdio" => "stdio",
        _ => return ExitCode::FAILURE,
    };
    if args.next().is_some() || std::env::vars_os().next().is_some() {
        return ExitCode::FAILURE;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return ExitCode::FAILURE;
    };
    let Some(uri) = root_uri(&cwd) else {
        return ExitCode::FAILURE;
    };
    let Some(root) = InstalledRoot::open(cwd) else {
        return ExitCode::FAILURE;
    };
    // Actual process identity is a nonsecret synthetic observation; driver
    // must independently recheck /proc and actual sealed executable digest.
    let marker = json!({"pid":std::process::id(),"parentPid":unsafe{libc::getppid()},
                     "argv":arg,"mode":if block{"blocked"}else{"normal"}})
    .to_string();
    if !root.marker("fixture-started", marker.as_bytes()) {
        return ExitCode::FAILURE;
    }
    run(Evidence::Installed(root), Some(uri), block)
}
fn run(evidence: Evidence, root: Option<String>, block: bool) -> ExitCode {
    if !evidence.installed() && !evidence.marker("fixture-started", b"started") {
        return ExitCode::FAILURE;
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut decoder = Decoder::new();
    let mut step = 0;
    let mut buf = [0u8; 4096];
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
            if frame.len() > 8192 {
                return ExitCode::FAILURE;
            }
            let Ok(msg) = serde_json::from_str::<Value>(&frame) else {
                return ExitCode::FAILURE;
            };
            let result = match step {
                0 if msg["method"] == "initialize"
                    && msg["id"] == 1
                    && msg["params"]["rootUri"].as_str().is_some_and(|s| {
                        root.as_ref()
                            .map_or_else(|| s.ends_with("/fixture%20project"), |r| s == r)
                    }) =>
                {
                    if evidence.installed()
                        && msg
                            != json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                                "processId":unsafe{libc::getppid()},"rootUri":root,"capabilities":{"general":{"positionEncodings":["utf-16"]}}
                            }})
                    {
                        return ExitCode::FAILURE;
                    }
                    expected_uri =
                        format!("{}/note.rs", msg["params"]["rootUri"].as_str().unwrap());
                    if !evidence.marker("fixture-initialize-received", b"init-received") {
                        return ExitCode::FAILURE;
                    }
                    Some(
                        json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":1,"hoverProvider":true}}),
                    )
                }
                1 if msg["method"] == "initialized" => {
                    if evidence.installed()
                        && msg != json!({"jsonrpc":"2.0","method":"initialized","params":{}})
                    {
                        return ExitCode::FAILURE;
                    }
                    None
                }
                2 if msg["method"] == "textDocument/didOpen"
                    && msg["params"]["textDocument"]["uri"] == expected_uri
                    && msg["params"]["textDocument"]["text"] == TEXT =>
                {
                    if evidence.installed()
                        && msg
                            != json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
                        "textDocument":{"uri":expected_uri,"languageId":"rust","version":1,"text":TEXT}}})
                    {
                        return ExitCode::FAILURE;
                    }
                    if !evidence.marker("fixture-document-received", b"document-received") {
                        return ExitCode::FAILURE;
                    }
                    None
                }
                3 if msg["method"] == "textDocument/hover"
                    && msg["id"] == 2
                    && msg["params"]["textDocument"]["uri"] == expected_uri
                    && msg["params"]["position"] == json!({"line":0,"character":4}) =>
                {
                    if evidence.installed()
                        && msg
                            != json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{
                        "textDocument":{"uri":expected_uri},"position":{"line":0,"character":4}}})
                    {
                        return ExitCode::FAILURE;
                    }
                    if (block || evidence.installed())
                        && !evidence.marker("fixture-hover-received", b"hover-received")
                    {
                        return ExitCode::FAILURE;
                    }
                    if block {
                        std::thread::sleep(Duration::from_secs(30));
                    }
                    Some(json!({"contents":{"kind":"plaintext","value":HOVER}}))
                }
                4 if msg["method"] == "shutdown" && msg["id"] == 3 => {
                    if evidence.installed()
                        && msg != json!({"jsonrpc":"2.0","id":3,"method":"shutdown"})
                    {
                        return ExitCode::FAILURE;
                    }
                    Some(Value::Null)
                }
                5 if msg["method"] == "exit" => {
                    if evidence.installed()
                        && (msg != json!({"jsonrpc":"2.0","method":"exit"})
                            || !evidence.marker("fixture-clean-exit", b"clean-exit"))
                    {
                        return ExitCode::FAILURE;
                    }
                    return ExitCode::SUCCESS;
                }
                _ => return ExitCode::FAILURE,
            };
            step += 1;
            if let Some(result) = result {
                let wire = json!({"jsonrpc":"2.0","id":msg["id"],"result":result}).to_string();
                let Ok(frame) = encode(&wire) else {
                    return ExitCode::FAILURE;
                };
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
