#![cfg(all(
    target_os = "linux",
    feature = "synthetic-stdio",
    feature = "native-reviewed-host"
))]
use language_service::{
    positions::Position,
    reviewed_host::{Cancellation, Error, NativeDecision, Scope, Selection, Session},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(1);
struct Fixture {
    root: PathBuf,
    project: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pixh-installed-lsp-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let project = root.join("fixture project");
        DirBuilder::new().mode(0o700).create(&project).unwrap();
        let mut doc = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(project.join("note.rs"))
            .unwrap();
        doc.write_all(b"let x = 1;").unwrap();
        Self { root, project }
    }
    fn select(&self, blocked: bool, args: Vec<String>) -> Selection {
        Selection::from_native_selection(program(blocked), &self.project, args, scope()).unwrap()
    }
    fn marker(&self, name: &str) -> Vec<u8> {
        fs::read(self.project.join(name)).unwrap()
    }
    fn absent(&self, name: &str) -> bool {
        !self.project.join(name).exists()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
fn scope() -> Scope {
    Scope {
        workspace_id: 1,
        workspace_epoch: 2,
        revision: 3,
        root_selection_id: 4,
    }
}
fn program(blocked: bool) -> &'static Path {
    Path::new(if blocked {
        env!("CARGO_BIN_EXE_language-service-reviewed-stdio-blocked-fixture")
    } else {
        env!("CARGO_BIN_EXE_language-service-reviewed-stdio-fixture")
    })
}
fn process_stamp(pid: u32) -> Option<(u32, u32, u64)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    Some((
        fields.get(1)?.parse().ok()?,
        fields.get(2)?.parse().ok()?,
        fields.get(19)?.parse().ok()?,
    ))
}
fn assert_owned_fixture(f: &Fixture, blocked: bool, argv: &str) -> (u32, (u32, u32, u64)) {
    let value: serde_json::Value = serde_json::from_slice(&f.marker("fixture-started")).unwrap();
    let pid = u32::try_from(value["pid"].as_u64().unwrap()).unwrap();
    assert_eq!(value["parentPid"], std::process::id());
    assert_eq!(value["argv"], argv);
    assert_eq!(value["mode"], if blocked { "blocked" } else { "normal" });
    assert_eq!(value.as_object().unwrap().len(), 4);
    let stamp = process_stamp(pid).expect("actual child");
    assert_eq!(stamp.0, std::process::id());
    assert_eq!(stamp.1, pid, "LSP owns a distinct process group");
    let actual = fs::read(format!("/proc/{pid}/exe")).expect("sealed exact executable");
    assert_eq!(
        Sha256::digest(actual),
        Sha256::digest(fs::read(program(blocked)).unwrap())
    );
    assert_eq!(f.marker("fixture-initialize-received"), b"init-received");
    (pid, stamp)
}
fn assert_stopped(pid: u32, stamp: (u32, u32, u64)) {
    assert_ne!(process_stamp(pid), Some(stamp), "original process remains");
}
fn open_document(f: &Fixture, session: &mut Session) {
    let reviewed = session
        .review_document(scope(), Path::new("note.rs"), "rust")
        .unwrap();
    assert_eq!(reviewed.view().bytes, 10);
    assert_eq!(
        reviewed.view().sha256,
        <[u8; 32]>::from(Sha256::digest(b"let x = 1;"))
    );
    assert!(f.absent("fixture-document-received"));
    session
        .open_reviewed_document(scope(), reviewed, NativeDecision::Approve)
        .unwrap();
}
fn hover(session: &mut Session) -> Result<Option<String>, Error> {
    session.hover(
        scope(),
        Position {
            line: 0,
            character: 4,
        },
    )
}

#[test]
fn actual_ordinary_stdio_fixture_exact_child_document_hover_stop_and_replay_refusal() {
    let f = Fixture::new();
    let mut session = Session::start(
        f.select(false, vec!["--stdio".into()]),
        NativeDecision::Approve,
        scope(),
        Cancellation::default(),
    )
    .unwrap();
    let (pid, stamp) = assert_owned_fixture(&f, false, "stdio");
    assert!(f.absent("fixture-document-received"));
    assert!(f.absent("fixture-hover-received"));
    open_document(&f, &mut session);
    assert_eq!(
        hover(&mut session).unwrap().as_deref(),
        Some("fixture trusted hover")
    );
    assert_eq!(f.marker("fixture-document-received"), b"document-received");
    assert_eq!(f.marker("fixture-hover-received"), b"hover-received");
    // Same real owner stop as the native desktop (not protocol-test close).
    session.stop().unwrap();
    assert_stopped(pid, stamp);
    assert!(f.absent("fixture-clean-exit"));
    let start = f.marker("fixture-started");
    // Explicit fresh manual selection against the same used fixture is
    // refused by the synthetic peer, not an automatic process replay.
    assert!(Session::start(
        f.select(false, Vec::new()),
        NativeDecision::Approve,
        scope(),
        Cancellation::default()
    )
    .is_err());
    assert_eq!(f.marker("fixture-started"), start);
    assert_eq!(f.marker("fixture-hover-received"), b"hover-received");
}

#[test]
fn actual_no_arguments_fixture_launch_denial_and_document_denial_zero_markers() {
    let f = Fixture::new();
    assert!(matches!(
        Session::start(
            f.select(false, Vec::new()),
            NativeDecision::Deny,
            scope(),
            Cancellation::default()
        ),
        Err(Error::Denied)
    ));
    assert!(f.absent("fixture-started"));
    let mut session = Session::start(
        f.select(false, Vec::new()),
        NativeDecision::Approve,
        scope(),
        Cancellation::default(),
    )
    .unwrap();
    let (pid, stamp) = assert_owned_fixture(&f, false, "none");
    let review = session
        .review_document(scope(), Path::new("note.rs"), "rust")
        .unwrap();
    assert!(matches!(
        session.open_reviewed_document(scope(), review, NativeDecision::Deny),
        Err(Error::Denied)
    ));
    // Native adapter closes on any failed/denied document review.
    session.stop().unwrap();
    assert_stopped(pid, stamp);
    assert!(f.absent("fixture-document-received"));
    assert!(f.absent("fixture-hover-received"));
}

#[test]
fn actual_blocked_ordinary_fixture_after_received_hover_cancel_reaps_exact_child() {
    let f = Fixture::new();
    let cancel = Cancellation::default();
    let mut session = Session::start(
        f.select(true, vec!["--stdio".into()]),
        NativeDecision::Approve,
        scope(),
        cancel.clone(),
    )
    .unwrap();
    let (pid, stamp) = assert_owned_fixture(&f, true, "stdio");
    open_document(&f, &mut session);
    let marker = f.project.join("fixture-hover-received");
    let started = Instant::now();
    let signal = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if fs::read(&marker).is_ok_and(|v| v == b"hover-received") {
                cancel.cancel();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.cancel();
        panic!("actual synthetic hover was not received");
    });
    assert!(matches!(hover(&mut session), Err(Error::Cancelled)));
    signal.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    session.stop().unwrap();
    assert_stopped(pid, stamp);
    assert_eq!(f.marker("fixture-document-received"), b"document-received");
    assert_eq!(f.marker("fixture-hover-received"), b"hover-received");
    assert!(f.absent("fixture-clean-exit"));
}

#[test]
fn ordinary_fixture_rejects_nonstandard_args_or_nonprivate_root_without_start_marker() {
    let f = Fixture::new();
    assert!(Session::start(
        f.select(false, vec!["--qa-reviewed-owner".into()]),
        NativeDecision::Approve,
        scope(),
        Cancellation::default()
    )
    .is_err());
    assert!(f.absent("fixture-started"));
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&f.project, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Session::start(
        f.select(false, Vec::new()),
        NativeDecision::Approve,
        scope(),
        Cancellation::default()
    )
    .is_err());
    assert!(f.absent("fixture-started"));
}
