//! Private Windows fixture-only read/list feasibility tests.
//! All entry points create their own scratch; never a user-specified root.
use super::windows_ntfs::{MAX_LIST, MAX_READ, ReadOnlyRoot, Refusal, parse_batch, path_component};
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

fn fixture_root(scratch: &Scratch) -> windows_ntfs::Result<ReadOnlyRoot> {
    let anchor =
        native_open(None, native_absolute(&scratch.0), false).map_err(|_| Refusal::Unavailable)?;
    let volume = prove_ntfs(&anchor);
    ReadOnlyRoot::from_held_anchor(anchor, "project", volume)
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
    assert_eq!(names, ["bad.txt", "embedded-nul.txt", "huge.txt", "nested"]);
    assert_eq!(excluded, 6);
    assert_eq!(root.list(&["nested"]), Ok((vec!["inside.txt".into()], 0)));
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
