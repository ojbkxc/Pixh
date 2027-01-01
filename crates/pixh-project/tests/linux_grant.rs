#![cfg(target_os = "linux")]

use pixh_project::{
    AccessRequest, CurrentWorkspace, EntryKind, Error, MAX_LIST_ENTRIES, MAX_TEXT_BYTES,
    ProjectGrant,
};
use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs as unix_fs},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pixh-project-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn project(&self) -> PathBuf {
        let project = self.0.join("project");
        fs::create_dir(&project).unwrap();
        project
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Unique owned synthetic fixture only. No user path is accepted.
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const CURRENT: CurrentWorkspace = CurrentWorkspace {
    workspace_id: 4,
    workspace_epoch: 7,
    revision: 8,
};
const REQUEST: AccessRequest = AccessRequest {
    grant_id: 1,
    workspace_id: 4,
    workspace_epoch: 7,
    expected_revision: 8,
};

fn components(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn grant(path: &Path) -> ProjectGrant {
    // Trusted synthetic native picker fixture, not a real OS dialog proof.
    ProjectGrant::from_native_selection(1, CURRENT, path).unwrap()
}

#[test]
fn actual_linux_list_read_and_scope_cas() {
    let scratch = Scratch::new();
    let root = scratch.project();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src").join("文件.txt"), "本地文本\n").unwrap();
    fs::write(root.join("README.md"), "hello\n").unwrap();
    fs::write(root.join("secrets.json"), "do not read").unwrap();
    fs::write(root.join(".env"), "do not read").unwrap();
    let allowed = grant(&root);
    let list = allowed.list(CURRENT, REQUEST, &[]).unwrap();
    assert_eq!(list.excluded, 2);
    assert_eq!(list.entries.len(), 2);
    assert_eq!(list.entries[0].name, "README.md");
    assert_eq!(list.entries[0].kind, EntryKind::File);
    assert_eq!(list.entries[0].bytes, Some(6));
    assert_eq!(list.entries[1].name, "src");
    assert_eq!(list.entries[1].kind, EntryKind::Directory);
    assert_eq!(list.entries[1].bytes, None);
    let file = allowed
        .read_text(CURRENT, REQUEST, &components(&["src", "文件.txt"]))
        .unwrap();
    assert_eq!(file.text, "本地文本\n");
    assert_eq!(file.bytes, file.text.len());
    assert_eq!(
        allowed.read_text(CURRENT, REQUEST, &components(&[".env"])),
        Err(Error::InvalidPath)
    );
    assert_eq!(
        allowed.list(
            CURRENT,
            AccessRequest {
                expected_revision: 7,
                ..REQUEST
            },
            &[]
        ),
        Err(Error::ScopeMismatch)
    );
    assert_eq!(
        allowed.read_text(
            CurrentWorkspace {
                workspace_epoch: 8,
                ..CURRENT
            },
            REQUEST,
            &components(&["README.md"])
        ),
        Err(Error::ScopeMismatch)
    );
    // A genuine fresh native snapshot may advance while the same scope lives;
    // matching expected revision is still mandatory, not the original rev.
    assert_eq!(
        allowed
            .read_text(
                CurrentWorkspace {
                    revision: 9,
                    ..CURRENT
                },
                AccessRequest {
                    expected_revision: 9,
                    ..REQUEST
                },
                &components(&["README.md"])
            )
            .unwrap()
            .text,
        "hello\n"
    );
}

#[test]
fn actual_linux_symlink_hardlink_and_special_file_are_never_read() {
    let scratch = Scratch::new();
    let root = scratch.project();
    let outside = scratch.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("private.txt"), "outside").unwrap();
    unix_fs::symlink(&outside, root.join("linked-dir")).unwrap();
    unix_fs::symlink(outside.join("private.txt"), root.join("linked-file")).unwrap();
    fs::hard_link(outside.join("private.txt"), root.join("hard-file")).unwrap();
    let fifo = std::ffi::CString::new(root.join("fifo").as_os_str().as_bytes()).unwrap();
    // SAFETY: create a named pipe only inside this fresh disposable fixture.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    fs::write(root.join("safe.txt"), "safe").unwrap();
    let allowed = grant(&root);
    let list = allowed.list(CURRENT, REQUEST, &[]).unwrap();
    assert_eq!(list.excluded, 4);
    assert_eq!(
        list.entries
            .iter()
            .map(|x| x.name.as_str())
            .collect::<Vec<_>>(),
        ["safe.txt"]
    );
    for names in [
        vec!["linked-dir", "private.txt"],
        vec!["linked-file"],
        vec!["hard-file"],
    ] {
        assert_eq!(
            allowed.read_text(CURRENT, REQUEST, &components(&names)),
            Err(Error::UnsafePath)
        );
    }
    assert_eq!(
        allowed.read_text(CURRENT, REQUEST, &components(&["fifo"])),
        Err(Error::NotTextFile)
    );
    assert_eq!(
        allowed.read_text(
            CURRENT,
            REQUEST,
            &components(&["..", "outside", "private.txt"])
        ),
        Err(Error::InvalidPath)
    );
    assert_eq!(
        allowed.list(CURRENT, REQUEST, &components(&["linked-dir"])),
        Err(Error::UnsafePath)
    );
}

#[test]
fn actual_linux_root_replacement_requires_fresh_native_grant() {
    let scratch = Scratch::new();
    let root = scratch.project();
    fs::write(root.join("same.txt"), "original").unwrap();
    let allowed = grant(&root);
    fs::rename(&root, scratch.0.join("moved")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("same.txt"), "replacement").unwrap();
    assert_eq!(allowed.list(CURRENT, REQUEST, &[]), Err(Error::Changed));
    assert_eq!(
        allowed.read_text(CURRENT, REQUEST, &components(&["same.txt"])),
        Err(Error::Changed)
    );
    drop(allowed);
    let selected_again = ProjectGrant::from_native_selection(2, CURRENT, &root).unwrap();
    assert_eq!(
        selected_again.read_text(CURRENT, REQUEST, &components(&["same.txt"])),
        Err(Error::ScopeMismatch)
    );
    assert_eq!(
        selected_again
            .read_text(
                CURRENT,
                AccessRequest {
                    grant_id: 2,
                    ..REQUEST
                },
                &components(&["same.txt"])
            )
            .unwrap()
            .text,
        "replacement"
    );
}

#[test]
fn actual_linux_root_symlink_and_nested_link_refused() {
    let scratch = Scratch::new();
    let root = scratch.project();
    fs::create_dir(root.join("child")).unwrap();
    let alias = scratch.0.join("alias");
    unix_fs::symlink(&root, &alias).unwrap();
    for path in [&alias, &alias.join("child")] {
        assert!(matches!(
            ProjectGrant::from_native_selection(1, CURRENT, path),
            Err(Error::UnsafePath | Error::NotDirectory)
        ));
    }
    assert!(matches!(
        ProjectGrant::from_native_selection(1, CURRENT, &root.join(".")),
        Err(Error::InvalidPath)
    ));
}

#[test]
fn actual_linux_binary_size_and_listing_limits_refuse_without_partial_success() {
    let scratch = Scratch::new();
    let root = scratch.project();
    fs::write(root.join("large.txt"), vec![b'a'; MAX_TEXT_BYTES + 1]).unwrap();
    fs::write(root.join("binary.txt"), [0xff]).unwrap();
    fs::write(root.join("zero-byte.txt"), [b'a', 0, b'b']).unwrap();
    fs::write(root.join("empty.txt"), []).unwrap();
    let allowed = grant(&root);
    assert_eq!(
        allowed.read_text(CURRENT, REQUEST, &components(&["large.txt"])),
        Err(Error::TooLarge)
    );
    assert_eq!(
        allowed.read_text(CURRENT, REQUEST, &components(&["binary.txt"])),
        Err(Error::NonText)
    );
    assert_eq!(
        allowed.read_text(CURRENT, REQUEST, &components(&["zero-byte.txt"])),
        Err(Error::NonText)
    );
    assert_eq!(
        allowed
            .read_text(CURRENT, REQUEST, &components(&["empty.txt"]))
            .unwrap()
            .text,
        ""
    );
    fs::create_dir(root.join("many")).unwrap();
    for i in 0..=MAX_LIST_ENTRIES {
        fs::write(root.join("many").join(format!("item-{i}.txt")), "").unwrap();
    }
    assert_eq!(
        allowed.list(CURRENT, REQUEST, &components(&["many"])),
        Err(Error::TooManyEntries)
    );
    let hidden = root.join("many-hidden");
    fs::create_dir(&hidden).unwrap();
    for i in 0..=4096 {
        fs::write(hidden.join(format!(".excluded-{i}")), "").unwrap();
    }
    assert_eq!(
        allowed.list(CURRENT, REQUEST, &components(&["many-hidden"])),
        Err(Error::TooManyEntries)
    );
}
