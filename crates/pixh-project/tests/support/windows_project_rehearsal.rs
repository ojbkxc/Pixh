//! Private Windows fixture-only read/list feasibility module.
//! Never linked into ordinary Pixh or ProjectGrant. All entry points are
//! private tests that create their own scratch; no user-specified root.
use super::*;
use std::{collections::BTreeSet, mem::offset_of};

const MAX_READ: usize = pixh_project::MAX_TEXT_BYTES;
const MAX_LIST: usize = pixh_project::MAX_LIST_ENTRIES;
const MAX_SCAN: usize = 4096;
const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 4;
const FILE_ATTRIBUTE_DEVICE: u32 = 0x40;
const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x4000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x40000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
const REJECT_ATTRIBUTES: u32 = FILE_ATTRIBUTE_HIDDEN
    | FILE_ATTRIBUTE_SYSTEM
    | FILE_ATTRIBUTE_DEVICE
    | FILE_ATTRIBUTE_TEMPORARY
    | FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_ENCRYPTED
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const ERROR_NO_MORE_FILES: i32 = 18;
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

#[repr(C)]
#[derive(Clone, Copy)]
struct FileBasicInfo {
    creation: i64,
    access: i64,
    write: i64,
    change: i64,
    attributes: u32,
}
#[repr(C)]
struct FileIdExtdDirectoryInfo {
    next: u32,
    index: u32,
    creation: i64,
    access: i64,
    write: i64,
    change: i64,
    end: i64,
    allocation: i64,
    attributes: u32,
    name_bytes: u32,
    ea_size: u32,
    tag: u32,
    id: [u8; 16],
    name: [u16; 1],
}
const _: () = {
    assert!(size_of::<FileBasicInfo>() == 40);
    assert!(offset_of!(FileIdExtdDirectoryInfo, name) == 88);
    assert!(offset_of!(FileIdExtdDirectoryInfo, id) == 72);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Path,
    Unsafe,
    Changed,
    Unavailable,
    TooLarge,
    TooMany,
    NonText,
}
type Result<T> = std::result::Result<T, Refusal>;

fn query<T: Copy>(h: &OwnedHandle, class: i32) -> Result<T> {
    let mut v = MaybeUninit::<T>::zeroed();
    if unsafe {
        GetFileInformationByHandleEx(
            h.as_raw_handle(),
            class,
            v.as_mut_ptr().cast(),
            size_of::<T>() as u32,
        )
    } == 0
    {
        return Err(Refusal::Unavailable);
    }
    Ok(unsafe { v.assume_init() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    id: FileIdInfo,
    directory: bool,
    attributes: u32,
    length: i64,
    creation: i64,
    write: i64,
    change: i64,
}
fn stamp(h: &OwnedHandle, volume: u64) -> Result<Stamp> {
    let t: FileAttributeTagInfo = query(h, 9)?;
    let s: FileStandardInfo = query(h, 1)?;
    let i: FileIdInfo = query(h, 18)?;
    let b: FileBasicInfo = query(h, 0)?;
    if unsafe { GetFileType(h.as_raw_handle()) } != FILE_TYPE_DISK
        || t.attributes & REJECT_ATTRIBUTES != 0
        || t.tag != 0
        || t.attributes != b.attributes
        || i.volume != volume
        || s.directory > 1
        || s.delete_pending != 0
        || (t.attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != (s.directory == 1)
        || (s.directory == 0 && (s.links != 1 || s.end_of_file < 0))
    {
        return Err(Refusal::Unsafe);
    }
    Ok(Stamp {
        id: i,
        directory: s.directory == 1,
        attributes: t.attributes,
        length: if s.directory == 1 { 0 } else { s.end_of_file },
        creation: b.creation,
        write: b.write,
        change: b.change,
    })
}

// Deliberately narrower than cross-platform product vocabulary: fixture names
// are ASCII and only known non-secret names, no DOS device/extension aliases.
fn path_component(name: &str) -> Result<Vec<u16>> {
    let w = component(name).ok_or(Refusal::Path)?;
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    let ext = lower.rsplit_once('.').map_or("", |(_, x)| x);
    if matches!(
        stem,
        "credentials"
            | "credential"
            | "secrets"
            | "secret"
            | "password"
            | "passwords"
            | "id_rsa"
            | "id_dsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "auth"
            | "token"
            | "tokens"
            | "apikey"
            | "api-key"
            | "api_key"
            | "api_keys"
            | "api-keys"
            | "private_key"
            | "private-key"
            | "service-account"
            | "service_account"
    ) || matches!(ext, "pem" | "key" | "p12" | "pfx" | "kdbx" | "ppk")
        || stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|s| s.len() == 1 && matches!(s.as_bytes()[0], b'1'..=b'9'))
    {
        return Err(Refusal::Path);
    }
    Ok(w)
}
fn relative(parent: &OwnedHandle, name: &str, data: bool) -> Result<OwnedHandle> {
    native_open(Some(parent), path_component(name)?, data).map_err(|_| Refusal::Unavailable)
}
fn validate_path(parts: &[&str], empty: bool) -> Result<()> {
    if (!empty && parts.is_empty())
        || parts.len() > pixh_project::MAX_PATH_COMPONENTS
        || parts.iter().map(|p| p.len() + 1).sum::<usize>() > pixh_project::MAX_PATH_BYTES
    {
        return Err(Refusal::Path);
    }
    for p in parts {
        path_component(p)?;
    }
    Ok(())
}

struct Held {
    h: OwnedHandle,
    stamp: Stamp,
}
// Never construct from an arbitrary caller-supplied Path. Root is precisely
// the direct "project" child of the test-created scratch directory.
struct FixtureRoot {
    anchor: OwnedHandle,
    anchor_id: FileIdInfo,
    root: Held,
    volume: u64,
}
impl FixtureRoot {
    fn open(scratch: &Scratch) -> Result<Self> {
        let anchor = native_open(None, native_absolute(&scratch.0), false)
            .map_err(|_| Refusal::Unavailable)?;
        let volume = prove_ntfs(&anchor);
        let a = stamp(&anchor, volume)?;
        if !a.directory {
            return Err(Refusal::Unsafe);
        }
        let h = relative(&anchor, "project", false)?;
        let s = stamp(&h, volume)?;
        if !s.directory {
            return Err(Refusal::Unsafe);
        }
        Ok(Self {
            anchor,
            anchor_id: a.id,
            root: Held { h, stamp: s },
            volume,
        })
    }
    fn check_root(&self) -> Result<()> {
        let anchor = stamp(&self.anchor, self.volume)?;
        let root = stamp(&self.root.h, self.volume)?;
        if !anchor.directory
            || !root.directory
            || anchor.id != self.anchor_id
            || root.id != self.root.stamp.id
        {
            return Err(Refusal::Changed);
        }
        let h = relative(&self.anchor, "project", false).map_err(|_| Refusal::Changed)?;
        let current = stamp(&h, self.volume)?;
        if !current.directory || current.id != self.root.stamp.id {
            return Err(Refusal::Changed);
        }
        Ok(())
    }
    fn chain(&self, parts: &[&str], directory: bool) -> Result<Vec<Held>> {
        validate_path(parts, directory)?;
        self.check_root()?;
        let mut held: Vec<Held> = Vec::with_capacity(parts.len());
        for (i, name) in parts.iter().enumerate() {
            let parent = held.last().map_or(&self.root.h, |p| &p.h);
            let h = relative(parent, name, false)?;
            let s = stamp(&h, self.volume)?;
            if s.directory != (directory || i + 1 < parts.len()) {
                return Err(Refusal::Unsafe);
            }
            held.push(Held { h, stamp: s });
        }
        self.revalidate(parts, &held)?;
        Ok(held)
    }
    fn revalidate(&self, parts: &[&str], held: &[Held]) -> Result<()> {
        self.check_root().map_err(|_| Refusal::Changed)?;
        if parts.len() != held.len() {
            return Err(Refusal::Changed);
        }
        // Fresh chain from root, not only the retained parent handles.
        // All old handles retained across both the original and new walk.
        let mut fresh: Vec<OwnedHandle> = Vec::with_capacity(parts.len());
        for (name, old) in parts.iter().zip(held) {
            let parent = fresh.last().unwrap_or(&self.root.h);
            let h = relative(parent, name, false).map_err(|_| Refusal::Changed)?;
            let now = stamp(&h, self.volume).map_err(|_| Refusal::Changed)?;
            let retained = stamp(&old.h, self.volume).map_err(|_| Refusal::Changed)?;
            if now != old.stamp || retained != old.stamp {
                return Err(Refusal::Changed);
            }
            fresh.push(h);
        }
        self.check_root().map_err(|_| Refusal::Changed)
    }
    fn read(
        &self,
        parts: &[&str],
        before_data: impl FnOnce(),
        after_read: impl FnOnce(),
    ) -> Result<String> {
        let held = self.chain(parts, false)?;
        let leaf = held.last().ok_or(Refusal::Path)?;
        if leaf.stamp.length as u64 > MAX_READ as u64 {
            return Err(Refusal::TooLarge);
        }
        before_data();
        self.revalidate(parts, &held)?;
        let parent = held
            .len()
            .checked_sub(2)
            .and_then(|i| held.get(i))
            .map_or(&self.root.h, |p| &p.h);
        let data = relative(parent, parts.last().ok_or(Refusal::Path)?, true)?;
        if stamp(&data, self.volume)? != leaf.stamp {
            return Err(Refusal::Changed);
        }
        self.revalidate(parts, &held)?;
        let mut file = File::from(data);
        let mut bytes = Vec::new();
        (&mut file)
            .take((MAX_READ + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| Refusal::Unavailable)?;
        let data: OwnedHandle = file.into();
        if stamp(&data, self.volume)? != leaf.stamp || bytes.len() as i64 != leaf.stamp.length {
            return Err(Refusal::Changed);
        }
        // Fixture hook permits mutation after the read while metadata
        // handles remain held. No bytes escape until chain checked again.
        drop(data);
        after_read();
        self.revalidate(parts, &held)?;
        if bytes.len() > MAX_READ {
            return Err(Refusal::TooLarge);
        }
        if bytes.contains(&0) {
            return Err(Refusal::NonText);
        }
        String::from_utf8(bytes).map_err(|_| Refusal::NonText)
    }
    fn list(&self, parts: &[&str]) -> Result<(Vec<String>, usize)> {
        let held = self.chain(parts, true)?;
        let dir = held.last().unwrap_or(&self.root);
        let (parent, name) = if parts.is_empty() {
            (&self.anchor, "project")
        } else {
            (
                held.len()
                    .checked_sub(2)
                    .and_then(|i| held.get(i))
                    .map_or(&self.root.h, |p| &p.h),
                *parts.last().ok_or(Refusal::Path)?,
            )
        };
        // FILE_LIST_DIRECTORY uses the same bit as FILE_READ_DATA; do not
        // acquire it until actual type-neutral metadata proved a directory.
        let cursor = relative(parent, name, true)?;
        let cursor_stamp = stamp(&cursor, self.volume)?;
        let dir_stamp = stamp(&dir.h, self.volume)?;
        if cursor_stamp != dir_stamp || !cursor_stamp.directory {
            return Err(Refusal::Changed);
        }
        self.revalidate(parts, &held)?;
        let names = enumerate(&cursor)?;
        let mut allowed = Vec::new();
        let mut excluded = 0;
        let mut seen = BTreeSet::new();
        for (name, id, attributes, tag) in names {
            if name == "." || name == ".." {
                continue;
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(Refusal::Changed);
            }
            if path_component(&name).is_err() || attributes & REJECT_ATTRIBUTES != 0 || tag != 0 {
                excluded += 1;
                continue;
            }
            // Re-open by the enumerated single name; never trust listing
            // metadata alone. Disappeared/changed entries fail whole list.
            let h = relative(&dir.h, &name, false).map_err(|_| Refusal::Changed)?;
            match stamp(&h, self.volume) {
                Ok(s) if s.id.id == id && s.attributes == attributes => {
                    if allowed.len() >= MAX_LIST {
                        return Err(Refusal::TooMany);
                    }
                    allowed.push(name);
                }
                Err(Refusal::Unsafe) => excluded += 1,
                _ => return Err(Refusal::Changed),
            }
        }
        if stamp(&cursor, self.volume)? != cursor_stamp || stamp(&dir.h, self.volume)? != dir_stamp
        {
            return Err(Refusal::Changed);
        }
        self.revalidate(parts, &held)?;
        allowed.sort();
        Ok((allowed, excluded))
    }
}

type Item = (String, [u8; 16], u32, u32);
fn parse_batch(bytes: &[u8], items: &mut Vec<Item>) -> Result<()> {
    let mut pos = 0usize;
    let field = |b: &[u8], at: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            b.get(at..at + 4)
                .ok_or(Refusal::Unavailable)?
                .try_into()
                .map_err(|_| Refusal::Unavailable)?,
        ))
    };
    loop {
        let tail = bytes.get(pos..).ok_or(Refusal::Unavailable)?;
        let next = field(tail, 0)? as usize;
        let n = field(tail, 60)? as usize;
        // Windows WCHAR filename length in bytes, not nul-terminated.
        let end = 88usize.checked_add(n).ok_or(Refusal::Unavailable)?;
        let limit = if next == 0 { tail.len() } else { next };
        if n == 0
            || n > 510
            || !n.is_multiple_of(2)
            || end > limit
            || limit > tail.len()
            || (next != 0 && (!next.is_multiple_of(8) || next < end))
        {
            return Err(Refusal::Unavailable);
        }
        let name = String::from_utf16(
            &tail[88..end]
                .chunks_exact(2)
                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                .collect::<Vec<_>>(),
        )
        .map_err(|_| Refusal::Unavailable)?;
        if items.len() >= MAX_SCAN {
            return Err(Refusal::TooMany);
        }
        items.push((
            name,
            tail[72..88].try_into().map_err(|_| Refusal::Unavailable)?,
            field(tail, 56)?,
            field(tail, 68)?,
        ));
        if next == 0 {
            break;
        }
        pos = pos.checked_add(next).ok_or(Refusal::Unavailable)?;
    }
    Ok(())
}
fn enumerate(dir: &OwnedHandle) -> Result<Vec<Item>> {
    let mut result = Vec::new();
    // 64KiB initialized aligned storage; API supplies no returned-byte count.
    // Parser checks all offsets and lengths, zero name length is refused.
    let mut buffer = [0u64; 8192];
    for call in 0..=MAX_SCAN {
        buffer.fill(0);
        let ok = unsafe {
            GetFileInformationByHandleEx(
                dir.as_raw_handle(),
                if call == 0 { 20 } else { 19 },
                buffer.as_mut_ptr().cast(),
                size_of::<[u64; 8192]>() as u32,
            )
        };
        if ok == 0 {
            return if io::Error::last_os_error().raw_os_error() == Some(ERROR_NO_MORE_FILES) {
                Ok(result)
            } else {
                Err(Refusal::Unavailable)
            };
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size_of::<[u64; 8192]>())
        };
        parse_batch(bytes, &mut result)?;
    }
    Err(Refusal::TooMany)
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
    let root = FixtureRoot::open(&scratch).unwrap();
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
    let root = FixtureRoot::open(&scratch).unwrap();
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
