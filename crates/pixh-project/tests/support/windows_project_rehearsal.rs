//! Private Windows fixture-only read/list feasibility tests.
//! All entry points create their own scratch; never a user-specified root.
use super::windows_ntfs::read_list::{
    MAX_LIST, MAX_READ, ReadOnlyRoot, Refusal, parse_batch, path_component,
};
use super::*;

const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32;
}
fn mark_fixture_hidden(path: &Path) {
    let wide: Vec<u16> = path
        .canonicalize()
        .unwrap()
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    assert_ne!(
        unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) },
        0
    );
}

fn fixture_root(scratch: &Scratch) -> windows_ntfs::read_list::Result<ReadOnlyRoot> {
    let anchor =
        native_open(None, native_absolute(&scratch.0), false).map_err(|_| Refusal::Unavailable)?;
    let volume = prove_ntfs(&anchor);
    ReadOnlyRoot::from_held_anchor(anchor, "project", volume, None)
}

fn guard() {
    assert_eq!(
        std::env::var("PIXH_NTFS_PROOF_INTENT").as_deref(),
        Ok("verify-owned-ntfs-fixture-v1")
    );
    assert_eq!(std::env::var("RUNNER_OS").as_deref(), Ok("Windows"));
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
}
fn fixture() -> (Scratch, PathBuf, PathBuf) {
    let scratch = Scratch::new();
    let project = scratch.0.join("project");
    let outside = scratch.0.join("outside");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::create_dir(project.join("nested")).unwrap();
    fs::write(project.join("nested").join("inside.txt"), "inside").unwrap();
    fs::write(outside.join("inside.txt"), "outside").unwrap();
    (scratch, project, outside)
}

#[test]
#[ignore = "explicit disposable native Windows NTFS feasibility job only"]
fn private_fixture_bounded_read_list_and_refusal() {
    guard();
    let (scratch, project, outside) = fixture();
    fs::write(project.join("bad.txt"), [0xff]).unwrap();
    // NUL.txt is a DOS device alias (even with an extension), not a file.
    fs::write(project.join("embedded-nul.txt"), b"a\0b").unwrap();
    assert!(project.join("embedded-nul.txt").is_file());
    fs::write(project.join("huge.txt"), vec![b'x'; MAX_READ + 1]).unwrap();
    fs::write(project.join(".env"), "hidden").unwrap();
    fs::write(project.join("native-hidden.txt"), "hidden attribute").unwrap();
    mark_fixture_hidden(&project.join("native-hidden.txt"));
    fs::write(project.join("secret.txt"), "not exposed").unwrap();
    fs::hard_link(outside.join("inside.txt"), project.join("hard.txt")).unwrap();
    symlink_dir(&outside, project.join("link")).unwrap();
    let junction = Junction::new(project.join("junction"), &outside);
    let root = fixture_root(&scratch).unwrap();
    assert_eq!(
        root.read(&["nested", "inside.txt"], || {}, || {}),
        Ok("inside".into())
    );
    let (names, excluded) = root.list(&[]).unwrap();
    assert_eq!(
        names
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        ["bad.txt", "embedded-nul.txt", "huge.txt", "nested"]
    );
    assert_eq!(excluded, 6);
    assert_eq!(
        root.list(&["nested"]),
        Ok((
            vec![pixh_project::Entry {
                name: "inside.txt".into(),
                kind: pixh_project::EntryKind::File,
                bytes: Some(6)
            }],
            0
        ))
    );
    assert_eq!(root.read(&["bad.txt"], || {}, || {}), Err(Refusal::NonText));
    assert_eq!(
        root.read(&["embedded-nul.txt"], || {}, || {}),
        Err(Refusal::NonText)
    );
    assert_eq!(root.read(&["nul.txt"], || {}, || {}), Err(Refusal::Path));
    assert_eq!(
        root.read(&["huge.txt"], || {}, || {}),
        Err(Refusal::TooLarge)
    );
    for p in [
        &[".env"][..],
        &["native-hidden.txt"][..],
        &["secret.txt"][..],
        &["hard.txt"][..],
        &["link", "inside.txt"][..],
        &["junction", "inside.txt"][..],
        &["..", "outside", "inside.txt"][..],
        &["bad.txt:stream"][..],
    ] {
        assert!(root.read(p, || {}, || {}).is_err());
    }
    // Additional ordinary names exceed return limit; never truncate success.
    for i in 0..MAX_LIST {
        fs::write(project.join(format!("item-{i}.txt")), "x").unwrap();
    }
    assert_eq!(root.list(&[]), Err(Refusal::TooMany));
    drop(root);
    drop(junction);
}

#[test]
#[ignore = "explicit disposable native Windows NTFS feasibility job only"]
fn private_fixture_concurrent_mutation_at_read_boundaries_refused() {
    guard();
    let (scratch, project, outside) = fixture();
    let root = fixture_root(&scratch).unwrap();
    // MS-FSA FileRenameInformation and the native driver contract refuse a
    // directory rename while any descendant handle remains open. The actual
    // hosted runner returned Win32 ACCESS_DENIED here; do not widen sharing
    // or close that held leaf to manufacture an ancestor mutation.
    let p = project.clone();
    assert_eq!(
        root.read(
            &["nested", "inside.txt"],
            || {
                let error =
                    std::thread::spawn(move || fs::rename(p.join("nested"), p.join("moved")))
                        .join()
                        .unwrap()
                        .expect_err("ancestor with retained descendant unexpectedly renamed");
                assert_eq!(error.raw_os_error(), Some(5));
                assert!(!project.join("moved").exists());
            },
            || {}
        ),
        Ok("inside".into())
    );

    // A regular leaf has no open descendants. Its attribute-only handle is
    // retained across a real same-directory replacement; no share flags are
    // altered. Require the mutation to succeed, then refuse before opening
    // data on the newly substituted outside-pointing file symlink.
    let p = project.join("nested");
    let q = outside.join("inside.txt");
    assert_eq!(
        root.read(
            &["nested", "inside.txt"],
            || {
                std::thread::spawn(move || {
                    fs::rename(p.join("inside.txt"), p.join("moved.txt"))
                        .expect("actual leaf rename required");
                    symlink_file(&q, p.join("inside.txt"))
                        .expect("actual outside-pointing file symlink required");
                })
                .join()
                .unwrap();
            },
            || panic!("must not reach data read")
        ),
        Err(Refusal::Changed)
    );
    fs::remove_file(project.join("nested").join("inside.txt")).unwrap();
    fs::rename(
        project.join("nested").join("moved.txt"),
        project.join("nested").join("inside.txt"),
    )
    .unwrap();
    assert_eq!(
        root.read(&["nested", "inside.txt"], || {}, || {}),
        Ok("inside".into())
    );

    // Actual bytes are local fixture data, but a successful leaf replacement
    // between read and return must cause discard. Retain the metadata chain.
    let p = project.join("nested");
    assert_eq!(
        root.read(
            &["nested", "inside.txt"],
            || {},
            || {
                std::thread::spawn(move || {
                    fs::rename(p.join("inside.txt"), p.join("moved.txt"))
                        .expect("actual leaf rename required");
                    fs::write(p.join("inside.txt"), "replacement").unwrap();
                })
                .join()
                .unwrap();
            }
        ),
        Err(Refusal::Changed)
    );
    assert_eq!(
        root.read(&["nested", "inside.txt"], || {}, || {}),
        Ok("replacement".into())
    );
    drop(root);
}

#[test]
fn private_fixture_directory_record_bounds() {
    // Narrow current grammar: no DOS device aliases regardless of case,
    // no alternate streams or short-name tilde spellings.
    for name in [
        "CoM9.txt",
        "lPt2",
        "NUL.txt",
        "secret.TXT",
        "SHORT~1.TXT",
        "normal.txt:stream",
    ] {
        assert_eq!(path_component(name), Err(Refusal::Path));
    }
    assert!(path_component("Mixed-Case.txt").is_ok());
    // Pure parser test, no system access or fixture guard.
    let mut bad = [0u8; 96];
    assert!(parse_batch(&bad, &mut Vec::new()).is_err());
    bad[60..64].copy_from_slice(&2u32.to_le_bytes());
    bad[88..90].copy_from_slice(&(b'x' as u16).to_le_bytes());
    let mut out = Vec::new();
    parse_batch(&bad, &mut out).unwrap();
    assert_eq!(out[0].0, "x");
    bad[0..4].copy_from_slice(&89u32.to_le_bytes());
    assert!(parse_batch(&bad, &mut Vec::new()).is_err());
    bad[0..4].copy_from_slice(&0u32.to_le_bytes());
    bad[60..64].copy_from_slice(&3u32.to_le_bytes());
    assert!(parse_batch(&bad, &mut Vec::new()).is_err());
}

// Real synthetic ACL preparation only; never a library operation. Restrict
// every owned fixture node explicitly so the private grant cannot assume that
// inherited or merely readable ACLs constitute authorization.
#[repr(C)]
struct FixtureTokenUser {
    sid: *mut c_void,
    attributes: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(p: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: i32,
        buffer: *mut c_void,
        len: u32,
        returned: *mut u32,
    ) -> i32;
    fn InitializeAcl(acl: *mut c_void, len: u32, revision: u32) -> i32;
    fn AddAccessAllowedAce(acl: *mut c_void, revision: u32, mask: u32, sid: *const c_void) -> i32;
    fn SetSecurityInfo(
        handle: Handle,
        object: i32,
        flags: u32,
        owner: *const c_void,
        group: *const c_void,
        dacl: *mut c_void,
        sacl: *const c_void,
    ) -> u32;
}
fn private_fixture_acl(path: &Path, foreign: bool) {
    use std::{os::windows::io::FromRawHandle, ptr::null};
    let mut token = null_mut();
    assert_ne!(
        unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut token) },
        0
    );
    assert!(!token.is_null());
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0u32;
    assert_eq!(
        unsafe { GetTokenInformation(token.as_raw_handle(), 1, null_mut(), 0, &mut size) },
        0
    );
    assert!((size_of::<FixtureTokenUser>() as u32..=4096).contains(&size));
    let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    let mut returned = 0;
    assert_ne!(
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                1,
                buffer.as_mut_ptr().cast(),
                size,
                &mut returned,
            )
        },
        0
    );
    assert!(returned <= size && returned >= size_of::<FixtureTokenUser>() as u32);
    // Actual OS buffer; only passed back to Windows ACL API, never shown.
    let user = unsafe { &*buffer.as_ptr().cast::<FixtureTokenUser>() };
    assert!(!user.sid.is_null());
    let mut acl = [0u32; 128];
    let ptr = acl.as_mut_ptr().cast();
    assert_ne!(
        unsafe { InitializeAcl(ptr, size_of::<[u32; 128]>() as u32, 2) },
        0
    );
    assert_ne!(
        unsafe { AddAccessAllowedAce(ptr, 2, 0x001f01ff, user.sid) },
        0
    );
    // Fixed LocalSystem SID is deliberately foreign to this ordinary runner
    // user; it receives only attribute-read on a disposable synthetic FILE.
    // Never modify any real folder. The grant must refuse even this ACE.
    if foreign {
        let system_sid = [0x00000101u32, 0x05000000, 18];
        assert_ne!(
            unsafe { AddAccessAllowedAce(ptr, 2, 0x80, system_sid.as_ptr().cast()) },
            0
        );
    }
    let h = fs::OpenOptions::new()
        .access_mode(0x00080000 | 0x00040000 | 0x00020000 | 0x80)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .unwrap();
    assert_eq!(
        unsafe {
            SetSecurityInfo(
                h.as_raw_handle(),
                1,
                0x80000000 | 1 | 4,
                user.sid,
                null(),
                ptr,
                null(),
            )
        },
        0
    );
}
fn fixture_anchor(path: &Path) -> OwnedHandle {
    fs::OpenOptions::new()
        .access_mode(0x00020000 | 0x00100000 | 0x80)
        .share_mode(1)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .unwrap()
        .into()
}

#[test]
#[ignore = "explicit disposable native Windows NTFS feasibility job only"]
fn private_owned_grant_scope_and_real_protected_acl() {
    use pixh_project::{
        AccessRequest, CurrentWorkspace, Entry, EntryKind, Error, TextFile, WindowsOwnedGrant,
    };
    guard();
    let (scratch, project, outside) = fixture();
    let nested = project.join("nested");
    let inside = nested.join("inside.txt");
    let foreign = project.join("foreign.txt");
    let outside_file = outside.join("inside.txt");
    let link = project.join("link");
    fs::write(&foreign, "fixture only").unwrap();
    // Build the entire synthetic tree before changing any ACL. SetSecurityInfo
    // propagates inheritance changes into unprotected descendants; protecting
    // a parent first can strip all inherited access from an existing child.
    // The outside file is still inside this disposable Scratch and shares
    // its ACL with the hard link. The symlink itself, not its target, is
    // protected by private_fixture_acl's OPEN_REPARSE_POINT handle.
    fs::hard_link(&outside_file, project.join("hard.txt")).unwrap();
    symlink_dir(&outside, &link).unwrap();
    private_fixture_acl(&foreign, true);
    for p in [
        &inside,
        &outside_file,
        &link,
        &nested,
        &outside,
        &project,
        &scratch.0,
    ] {
        private_fixture_acl(p, false);
    }
    // Confirm that the intentionally excluded objects are actually reachable
    // as metadata under the synthetic owner, rather than excluded by an
    // accidental inherited-access failure or a missing object.
    assert_eq!(fs::read(&outside_file).unwrap(), b"outside");
    {
        let root = fixture_anchor(&project);
        let other = fixture_anchor(&outside);
        let hard = child(&root, "hard.txt", false).expect("fixture hard-link metadata");
        let original = child(&other, "inside.txt", false).expect("fixture outside-file metadata");
        assert_eq!(identity(&hard), identity(&original));
        assert_eq!(raw_standard(&hard).links, 2);
        let reparse = child(&root, "link", false).expect("fixture symlink metadata");
        assert_eq!(raw_tag(&reparse).tag, IO_REPARSE_TAG_SYMLINK);
        assert_ne!(
            raw_tag(&reparse).attributes & FILE_ATTRIBUTE_REPARSE_POINT,
            0
        );
        let foreign = child(&root, "foreign.txt", false).expect("fixture foreign-ACE metadata");
        assert_eq!(raw_standard(&foreign).links, 1);
    }
    let scope = CurrentWorkspace {
        workspace_id: 1,
        workspace_epoch: 7,
        revision: 9,
    };
    let request = AccessRequest {
        grant_id: 3,
        workspace_id: 1,
        workspace_epoch: 7,
        expected_revision: 9,
    };
    private_fixture_acl(&scratch.0, true);
    assert!(matches!(
        WindowsOwnedGrant::from_owned_anchor(3, scope, fixture_anchor(&scratch.0), "project"),
        Err(Error::UnsafePath)
    ));
    private_fixture_acl(&scratch.0, false);
    let grant =
        WindowsOwnedGrant::from_owned_anchor(3, scope, fixture_anchor(&scratch.0), "project")
            .unwrap();
    let names = grant.list(scope, request, &[]).unwrap();
    assert_eq!(
        names.entries,
        vec![Entry {
            name: "nested".into(),
            kind: EntryKind::Directory,
            bytes: None
        }]
    );
    assert_eq!(names.excluded, 3);
    let listing = grant.list(scope, request, &["nested".into()]).unwrap();
    assert_eq!(
        listing.entries,
        vec![Entry {
            name: "inside.txt".into(),
            kind: EntryKind::File,
            bytes: Some(6)
        }]
    );
    let parts = ["nested".into(), "inside.txt".into()];
    assert_eq!(
        grant.read_text(scope, request, &parts),
        Ok(TextFile {
            bytes: 6,
            text: "inside".into()
        })
    );
    assert_eq!(
        grant.read_text(
            scope,
            AccessRequest {
                expected_revision: 8,
                ..request
            },
            &parts
        ),
        Err(Error::ScopeMismatch)
    );
    assert_eq!(
        grant.read_text(
            CurrentWorkspace {
                workspace_epoch: 8,
                ..scope
            },
            request,
            &parts
        ),
        Err(Error::ScopeMismatch)
    );
    assert_eq!(
        grant.read_text(
            scope,
            AccessRequest {
                grant_id: 4,
                ..request
            },
            &parts
        ),
        Err(Error::ScopeMismatch)
    );
    for name in ["foreign.txt", "hard.txt", "link", "..", "inside.txt:stream"] {
        assert!(grant.read_text(scope, request, &[name.into()]).is_err());
    }
    // Introduce a foreign ACE after acquisition; all future IO must refuse,
    // not assume that initial ownership is permanent.
    private_fixture_acl(&inside, true);
    assert_eq!(
        grant.read_text(scope, request, &parts),
        Err(Error::UnsafePath)
    );
    private_fixture_acl(&inside, false);
    assert_eq!(
        grant.read_text(scope, request, &parts),
        Ok(TextFile {
            bytes: 6,
            text: "inside".into()
        })
    );
    private_fixture_acl(&project, true);
    assert!(grant.revalidate_native_candidate(scope, request).is_err());
    private_fixture_acl(&project, false);
    // If NTFS permits actual rename of a held root, the old exact anchor
    // binding cannot read it. Otherwise keep the native refusal honest.
    let moved = scratch.0.join("moved");
    match fs::rename(&project, &moved) {
        Ok(()) => {
            assert!(grant.revalidate_native_candidate(scope, request).is_err());
        }
        Err(error) => {
            assert!(matches!(error.raw_os_error(), Some(5 | 32)));
            assert!(grant.revalidate_native_candidate(scope, request).is_ok());
        }
    }
    drop(grant);
}

#[test]
#[ignore = "explicit disposable native Windows NTFS feasibility job only"]
fn private_native_selection_stays_pending_and_bound_to_owned_anchor() {
    use pixh_project::{AccessRequest, CurrentWorkspace, Error, TextFile, WindowsOwnedAnchor};
    guard();
    let (scratch, project, outside) = fixture();
    let nested = project.join("nested");
    let inside = nested.join("inside.txt");
    // Protect complete fixture leaf-first. The synthetic outside sibling
    // is deliberately ineligible by its actual foreign ACE, not a lost
    // inherited permission. It remains reachable by the fixture owner.
    private_fixture_acl(&outside.join("inside.txt"), false);
    private_fixture_acl(&outside, true);
    for p in [&inside, &nested, &project, &scratch.0] {
        private_fixture_acl(p, false);
    }
    assert_eq!(fs::read(outside.join("inside.txt")).unwrap(), b"outside");
    let scope = CurrentWorkspace {
        workspace_id: 2,
        workspace_epoch: 11,
        revision: 19,
    };
    let anchor = WindowsOwnedAnchor::from_trusted_handle(fixture_anchor(&scratch.0)).unwrap();
    let native_path = anchor.picker_start_path().unwrap();
    // The synthetic temp path returned by the retained OS handle, not a
    // renderer path or a path normalization. Its own root is not a child.
    assert!(native_path.is_absolute());
    assert!(
        anchor
            .capture_native_selection(5, scope, &native_path)
            .is_err()
    );
    let anchor = WindowsOwnedAnchor::from_trusted_handle(fixture_anchor(&scratch.0)).unwrap();
    assert!(
        anchor
            .capture_native_selection(6, scope, &native_path.join(outside.file_name().unwrap()))
            .is_err()
    );
    let anchor = WindowsOwnedAnchor::from_trusted_handle(fixture_anchor(&scratch.0)).unwrap();
    let pending = anchor
        .capture_native_selection(7, scope, &native_path.join("project"))
        .unwrap();
    assert_eq!(pending.display_path(), native_path.join("project"));
    assert!(pending.revalidate_for_native_consent(scope).is_ok());
    assert!(matches!(
        pending.finish_after_native_approval(CurrentWorkspace {
            revision: 20,
            ..scope
        }),
        Err(Error::ScopeMismatch)
    ));
    // Synthetic owner transition only, NOT a native dialog proof. The actual
    // Windows chooser adapter later calls this solely after affirmative UI.
    let anchor = WindowsOwnedAnchor::from_trusted_handle(fixture_anchor(&scratch.0)).unwrap();
    let pending = anchor
        .capture_native_selection(8, scope, &native_path.join("project"))
        .unwrap();
    let grant = pending.finish_after_native_approval(scope).unwrap();
    let request = AccessRequest {
        grant_id: 8,
        workspace_id: scope.workspace_id,
        workspace_epoch: scope.workspace_epoch,
        expected_revision: scope.revision,
    };
    assert_eq!(
        grant.read_text(scope, request, &["nested".into(), "inside.txt".into()]),
        Ok(TextFile {
            bytes: 6,
            text: "inside".into()
        })
    );
    drop(grant);
}

#[test]
#[ignore = "explicit disposable native Windows NTFS feasibility job only"]
fn private_existing_app_local_area_retains_chain_and_never_provisions() {
    use pixh_project::{
        AccessRequest, CurrentWorkspace, Entry, EntryKind, Error, TextFile, WindowsProjectsArea,
    };
    guard();
    let scratch = Scratch::new();
    // Synthetic application directory only, never the actual profile.
    let app = scratch.0.canonicalize().unwrap().join("com.ojbkxc.pixh");
    fs::create_dir(&app).unwrap();
    assert!(WindowsProjectsArea::open_existing_app_local(&app).is_err());
    let area_path = app.join("projects");
    assert!(!area_path.exists());
    fs::create_dir(&area_path).unwrap();
    let child_path = area_path.join("child");
    fs::create_dir(&child_path).unwrap();
    let text = child_path.join("note.txt");
    fs::write(&text, "synthetic").unwrap();
    for p in [&text, &child_path] {
        private_fixture_acl(p, false);
    }
    private_fixture_acl(&area_path, true);
    assert!(WindowsProjectsArea::open_existing_app_local(&app).is_err());
    private_fixture_acl(&area_path, false);
    let area = WindowsProjectsArea::open_existing_app_local(&app).unwrap();
    assert!(area.available());
    // This target separately compiles the actual native kernel helpers.
    // Prove the ancestor-only metadata check agrees with the held identity.
    {
        let root = fixture_anchor(&app);
        let volume = prove_ntfs(&root);
        assert_eq!(
            windows_ntfs::read_list::native_ancestor_identity(&root, volume),
            Ok(identity(&root))
        );
    }
    let scope = CurrentWorkspace {
        workspace_id: 9,
        workspace_epoch: 2,
        revision: 12,
    };
    let anchor = area.anchor().unwrap();
    let path = anchor.picker_start_path().unwrap();
    assert!(anchor.capture_native_selection(1, scope, &path).is_err());
    let pending = area
        .anchor()
        .unwrap()
        .capture_native_selection(2, scope, &path.join("child"))
        .unwrap();
    // Synthetic activation tests handle custody, not actual OS approval.
    let grant = pending.finish_after_native_approval(scope).unwrap();
    let request = AccessRequest {
        grant_id: 2,
        workspace_id: 9,
        workspace_epoch: 2,
        expected_revision: 12,
    };
    assert_eq!(
        grant.list(scope, request, &[]).unwrap().entries,
        vec![Entry {
            name: "note.txt".into(),
            kind: EntryKind::File,
            bytes: Some(9),
        }]
    );
    assert_eq!(
        grant.read_text(scope, request, &["note.txt".into()]),
        Ok(TextFile {
            bytes: 9,
            text: "synthetic".into(),
        })
    );
    private_fixture_acl(&area_path, true);
    assert!(!area.available());
    assert!(area.anchor().is_err());
    assert!(
        grant
            .read_text(scope, request, &["note.txt".into()])
            .is_err()
    );
    private_fixture_acl(&area_path, false);
    assert!(area.available());
    assert!(matches!(
        grant.list(
            scope,
            AccessRequest {
                expected_revision: 11,
                ..request
            },
            &[]
        ),
        Err(Error::ScopeMismatch)
    ));
    let alias = scratch.0.join("alias");
    symlink_dir(&scratch.0, &alias).unwrap();
    assert!(WindowsProjectsArea::open_existing_app_local(&alias.join("com.ojbkxc.pixh")).is_err());
    fs::remove_dir(&alias).unwrap();
    let moved = scratch.0.join("moved");
    match fs::rename(&app, &moved) {
        Ok(()) => {
            assert!(!area.available());
            assert!(
                grant
                    .read_text(scope, request, &["note.txt".into()])
                    .is_err()
            );
        }
        Err(error) => {
            assert!(matches!(error.raw_os_error(), Some(5 | 32)));
            assert!(area.available());
        }
    }
    drop(grant);
    drop(area);
}
