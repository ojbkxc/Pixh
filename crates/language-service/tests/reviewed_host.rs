#![cfg(all(
    target_os = "linux",
    feature = "synthetic-stdio",
    feature = "native-reviewed-host"
))]
use language_service::{
    positions::Position,
    reviewed_host::{Cancellation, Error, NativeDecision, Scope, Selection, Session},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(1);
struct Fixture {
    root: PathBuf,
    project: PathBuf,
    program: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pixh-lsp-owner-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let project = root.join("fixture project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("note.rs"), "let x = 1;").unwrap();
        let program = root.join("selected-lsp");
        fs::copy(
            env!("CARGO_BIN_EXE_language-service-stdio-fixture"),
            &program,
        )
        .unwrap();
        Self {
            root,
            project,
            program,
        }
    }
    fn select(&self, mode: &str) -> Selection {
        Selection::from_native_selection(
            &self.program,
            &self.project,
            vec![mode.to_owned()],
            scope(),
        )
        .unwrap()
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
#[test]
fn exact_selection_denial_stale_and_tamper_do_not_start() {
    let f = Fixture::new();
    let selection = f.select("--qa-reviewed-owner");
    assert_eq!(selection.view().args, ["--qa-reviewed-owner"]);
    assert!(matches!(
        Session::start(
            selection,
            NativeDecision::Deny,
            scope(),
            Cancellation::default()
        ),
        Err(Error::Denied)
    ));
    let selection = f.select("--qa-reviewed-owner");
    assert!(matches!(
        Session::start(
            selection,
            NativeDecision::Approve,
            Scope {
                revision: 4,
                ..scope()
            },
            Cancellation::default()
        ),
        Err(Error::Stale)
    ));
    let selection = f.select("--qa-reviewed-owner");
    fs::rename(&f.program, f.root.join("old")).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_language-service-stdio-fixture"),
        &f.program,
    )
    .unwrap();
    assert!(matches!(
        Session::start(
            selection,
            NativeDecision::Approve,
            scope(),
            Cancellation::default()
        ),
        Err(Error::FileChanged)
    ));
    assert!(!f.project.join("fixture-started").exists());
    let selection = f.select("--qa-reviewed-owner");
    fs::rename(&f.project, f.root.join("old-project")).unwrap();
    fs::create_dir(&f.project).unwrap();
    assert!(matches!(
        Session::start(
            selection,
            NativeDecision::Approve,
            scope(),
            Cancellation::default()
        ),
        Err(Error::FileChanged)
    ));
}
fn open(f: &Fixture, mode: &str, cancel: Cancellation) -> Session {
    let mut session =
        Session::start(f.select(mode), NativeDecision::Approve, scope(), cancel).unwrap();
    assert!(session.is_live(scope()).unwrap());
    assert!(matches!(
        session.review_document(scope(), Path::new("../outside"), "rust"),
        Err(Error::InvalidDocument)
    ));
    std::os::unix::fs::symlink(f.project.join("note.rs"), f.project.join("link.rs")).unwrap();
    assert!(matches!(
        session.review_document(scope(), Path::new("link.rs"), "rust"),
        Err(Error::InvalidDocument)
    ));
    let denied = session
        .review_document(scope(), Path::new("note.rs"), "rust")
        .unwrap();
    assert_eq!(denied.view().bytes, 10);
    assert!(matches!(
        session.open_reviewed_document(scope(), denied, NativeDecision::Deny),
        Err(Error::Denied)
    ));
    let stale = session
        .review_document(scope(), Path::new("note.rs"), "rust")
        .unwrap();
    fs::write(f.project.join("note.rs"), "let y = 2;").unwrap();
    assert!(matches!(
        session.open_reviewed_document(scope(), stale, NativeDecision::Approve),
        Err(Error::FileChanged)
    ));
    fs::write(f.project.join("note.rs"), "let x = 1;").unwrap();
    let document = session
        .review_document(scope(), Path::new("note.rs"), "rust")
        .unwrap();
    session
        .open_reviewed_document(scope(), document, NativeDecision::Approve)
        .unwrap();
    session
}
#[test]
fn actual_owner_runs_exact_elf_with_scoped_hover_and_clean_shutdown() {
    let f = Fixture::new();
    let mut session = open(&f, "--qa-reviewed-owner", Cancellation::default());
    assert!(matches!(
        session.hover(
            scope(),
            Position {
                line: 0,
                character: 99
            }
        ),
        Err(Error::InvalidDocument)
    ));
    assert_eq!(
        session
            .hover(
                scope(),
                Position {
                    line: 0,
                    character: 4
                }
            )
            .unwrap()
            .as_deref(),
        Some("fixture trusted hover")
    );
    session.close().unwrap();
}
#[test]
fn actual_blocked_query_cancels_and_reaps_without_replay() {
    let f = Fixture::new();
    let cancel = Cancellation::default();
    let mut session = open(&f, "--qa-reviewed-owner-block", cancel.clone());
    let start = Instant::now();
    let marker = f.project.join("fixture-hover-received");
    let signal = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if fs::read(&marker).is_ok_and(|bytes| bytes == b"hover-received") {
                cancel.cancel();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.cancel();
        panic!("actual peer did not acknowledge the blocked hover request");
    });
    assert!(matches!(
        session.hover(
            scope(),
            Position {
                line: 0,
                character: 4
            }
        ),
        Err(Error::Cancelled)
    ));
    signal.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    session.stop().unwrap();
}

#[test]
fn active_document_replacement_refuses_query_without_replay() {
    let f = Fixture::new();
    let mut session = open(&f, "--qa-reviewed-owner", Cancellation::default());
    fs::write(f.project.join("note.rs"), "let y = 2;").unwrap();
    assert!(matches!(
        session.hover(
            scope(),
            Position {
                line: 0,
                character: 4
            }
        ),
        Err(Error::FileChanged)
    ));
    session.stop().unwrap();
}
