//! Windows-only native API feasibility proof; never a product capability.
//! Creates only a uniquely owned temporary NTFS fixture. No shell, mount,
//! external access, elevated privilege or user-selected paths.
#![cfg(target_os = "windows")]

use std::{
    ffi::c_void,
    fs::{self, File},
    io::{self, Read},
    mem::{MaybeUninit, size_of},
    os::windows::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, symlink_dir, symlink_file},
        io::{AsRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::atomic::{AtomicU64, Ordering},
};

#[path = "../src/windows_ntfs.rs"]
mod windows_ntfs;
use windows_ntfs::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_TYPE_DISK, FileAttributeTagInfo,
    FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx, GetFileType,
    GetVolumeInformationByHandleW, Handle, component, native_open,
};

const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA0000003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000000C;
const FSCTL_SET_REPARSE_POINT: u32 = 0x000900A4;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn DeviceIoControl(
        handle: Handle,
        code: u32,
        input: *const c_void,
        input_size: u32,
        output: *mut c_void,
        output_size: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

fn info<T: Copy>(handle: &OwnedHandle, class: i32) -> T {
    // Only called with documented exact C-ABI structures above.
    let mut value = MaybeUninit::<T>::zeroed();
    assert_ne!(
        unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                class,
                value.as_mut_ptr().cast(),
                size_of::<T>() as u32,
            )
        },
        0,
        "metadata query failed"
    );
    unsafe { value.assume_init() }
}
fn raw_tag(handle: &OwnedHandle) -> FileAttributeTagInfo {
    info(handle, 9)
}
fn raw_standard(handle: &OwnedHandle) -> FileStandardInfo {
    info(handle, 1)
}
fn identity(handle: &OwnedHandle) -> FileIdInfo {
    info(handle, 18)
}

fn safe(handle: &OwnedHandle, volume: u64, directory: bool) -> bool {
    let tag = raw_tag(handle);
    let standard = raw_standard(handle);
    (unsafe { GetFileType(handle.as_raw_handle()) == FILE_TYPE_DISK })
        && tag.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && tag.tag == 0
        && (tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0) == directory
        && standard.directory == u8::from(directory)
        && standard.delete_pending == 0
        && (directory || standard.links == 1 && (0..=1048576).contains(&standard.end_of_file))
        && identity(handle).volume == volume
}

fn child(parent: &OwnedHandle, name: &str, data: bool) -> Option<OwnedHandle> {
    native_open(Some(parent), component(name)?, data).ok()
}
fn verified_child(
    parent: &OwnedHandle,
    name: &str,
    volume: u64,
    directory: bool,
) -> Option<OwnedHandle> {
    if !safe(parent, volume, true) {
        return None;
    }
    let node = child(parent, name, false)?;
    safe(&node, volume, directory).then_some(node)
}

fn file_read(parent: &OwnedHandle, name: &str, volume: u64) -> Option<String> {
    let meta = verified_child(parent, name, volume, false)?;
    let expected = identity(&meta);
    let data = child(parent, name, true)?;
    if !safe(&data, volume, false) || identity(&data) != expected || !safe(parent, volume, true) {
        return None;
    }
    let mut value = String::new();
    File::from(data)
        .take(1048577)
        .read_to_string(&mut value)
        .ok()?;
    if value.len() > 1048576 || value.contains('\0') {
        return None;
    }
    let final_meta = verified_child(parent, name, volume, false)?;
    (identity(&final_meta) == expected).then_some(value)
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pixh-ntfs-proof-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // Rust Windows remove_dir_all does not follow directory symlinks.
        // The only junction created below is explicitly removed first.
        fs::remove_dir_all(&self.0).expect("remove owned synthetic fixture");
    }
}
fn native_absolute(path: &Path) -> Vec<u16> {
    let canonical = path.canonicalize().unwrap();
    let wide: Vec<u16> = canonical.as_os_str().encode_wide().collect();
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    assert!(wide.starts_with(&prefix));
    let tail = &wide[prefix.len()..];
    assert!(tail.len() > 3 && tail[1] == b':' as u16 && tail[2] == b'\\' as u16);
    r"\??\".encode_utf16().chain(tail.iter().copied()).collect()
}
fn prove_ntfs(handle: &OwnedHandle) -> u64 {
    let mut filesystem = [0u16; 32];
    assert_ne!(
        unsafe {
            GetVolumeInformationByHandleW(
                handle.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            )
        },
        0
    );
    let n = filesystem.iter().position(|x| *x == 0).unwrap();
    assert_eq!(String::from_utf16(&filesystem[..n]).unwrap(), "NTFS");
    identity(handle).volume
}

// Fixture only: actual mount-point reparse tag on an empty directory, with
// target inside our same disposable scratch. No actual volume mount.
struct Junction(PathBuf);
impl Junction {
    fn new(path: PathBuf, target: &Path) -> Self {
        fs::create_dir(&path).unwrap();
        let substitute = native_absolute(target);
        let print: Vec<u16> = substitute[4..].to_vec();
        let lsub = u16::try_from(substitute.len() * 2).unwrap();
        let lprint = u16::try_from(print.len() * 2).unwrap();
        let print_offset = lsub + 2;
        let data_len = 8 + lsub + 2 + lprint + 2;
        let mut buf = Vec::with_capacity(8 + usize::from(data_len));
        buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        for n in [data_len, 0, 0, lsub, print_offset, lprint] {
            buf.extend(n.to_le_bytes());
        }
        for c in substitute.into_iter().chain([0]).chain(print).chain([0]) {
            buf.extend(c.to_le_bytes());
        }
        assert_eq!(buf.len(), 8 + usize::from(data_len));
        let handle = fs::OpenOptions::new()
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .unwrap();
        let mut returned = 0;
        let result = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                buf.as_ptr().cast(),
                buf.len() as u32,
                null_mut(),
                0,
                &mut returned,
                null_mut(),
            )
        };
        assert_ne!(
            result,
            0,
            "junction fixture could not be created: {:?}",
            io::Error::last_os_error()
        );
        Self(path)
    }
}
impl Drop for Junction {
    fn drop(&mut self) {
        fs::remove_dir(&self.0).expect("remove actual synthetic junction without traversing it");
    }
}

#[test]
#[ignore = "explicit disposable native Windows NTFS feasibility job only"]
fn actual_local_ntfs_handle_relative_static_proof() {
    assert_eq!(
        std::env::var("PIXH_NTFS_PROOF_INTENT").as_deref(),
        Ok("verify-owned-ntfs-fixture-v1")
    );
    assert_eq!(std::env::var("RUNNER_OS").as_deref(), Ok("Windows"));
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    let scratch = Scratch::new();
    let project = scratch.0.join("project");
    let outside = scratch.0.join("outside");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::create_dir(project.join("nested")).unwrap();
    fs::write(project.join("nested").join("inside.txt"), "inside").unwrap();
    fs::write(outside.join("inside.txt"), "outside").unwrap();
    fs::hard_link(outside.join("inside.txt"), project.join("hard.txt")).unwrap();
    symlink_dir(&outside, project.join("directory-link"))
        .expect("actual directory symbolic link privilege required");
    symlink_file(outside.join("inside.txt"), project.join("file-link"))
        .expect("actual file symbolic link privilege required");
    let junction = Junction::new(project.join("junction"), &outside);

    // Root also acquired by NtCreateFile (documented predecessor), not an
    // unsupported mixture of presumed interoperable creation APIs.
    let root = native_open(None, native_absolute(&project), false).unwrap();
    let volume = prove_ntfs(&root);
    assert!(safe(&root, volume, true));
    assert!(!safe(&root, volume ^ 1, true));
    let nested = verified_child(&root, "nested", volume, true).unwrap();
    assert_eq!(
        file_read(&nested, "inside.txt", volume).as_deref(),
        Some("inside")
    );
    assert_ne!(identity(&root), identity(&nested));

    for (name, expected_tag) in [
        ("directory-link", IO_REPARSE_TAG_SYMLINK),
        ("file-link", IO_REPARSE_TAG_SYMLINK),
        ("junction", IO_REPARSE_TAG_MOUNT_POINT),
    ] {
        let raw = child(&root, name, false)
            .expect("type-neutral no-reparse open must expose actual object");
        let tag = raw_tag(&raw);
        assert_ne!(tag.attributes & FILE_ATTRIBUTE_REPARSE_POINT, 0);
        assert_eq!(tag.tag, expected_tag);
        assert!(verified_child(&root, name, volume, true).is_none());
        assert!(file_read(&root, name, volume).is_none());
    }
    let hard = child(&root, "hard.txt", false).unwrap();
    assert_eq!(raw_standard(&hard).links, 2);
    assert!(file_read(&root, "hard.txt", volume).is_none());
    for escape in [
        "..",
        "../outside",
        r"..\outside",
        r"C:\outside",
        r"\??\C:\outside",
        "inside.txt:alternate",
        "NUL",
        "",
        "nested/inside.txt",
    ] {
        assert!(child(&root, escape, false).is_none());
    }
    // Actual hosted NTFS demonstrated that this attribute-only handle does
    // NOT deny rename just because FILE_SHARE_DELETE is absent. Exercise that
    // mutation while retaining the original directory object, not a pathname.
    let retained_id = identity(&nested);
    fs::rename(project.join("nested"), project.join("moved")).unwrap();
    assert_eq!(identity(&nested), retained_id);
    assert!(verified_child(&root, "nested", volume, true).is_none());
    fs::create_dir(project.join("nested")).unwrap();
    fs::write(project.join("nested").join("inside.txt"), "new identity").unwrap();
    let replacement = verified_child(&root, "nested", volume, true).unwrap();
    let old = verified_child(&root, "moved", volume, true).unwrap();
    assert_eq!(identity(&nested), retained_id);
    assert_eq!(identity(&old), retained_id);
    assert_ne!(identity(&replacement), retained_id);
    // A future grant must reopen the expected component and match the held
    // identity BEFORE granting data access. The original path is stale even
    // though the replacement is an otherwise safe ordinary directory.
    assert!(
        verified_child(&root, "nested", volume, true)
            .filter(|candidate| identity(candidate) == retained_id)
            .is_none()
    );
    assert_eq!(
        file_read(&nested, "inside.txt", volume).as_deref(),
        Some("inside")
    );
    assert_eq!(
        file_read(&replacement, "inside.txt", volume).as_deref(),
        Some("new identity")
    );
    assert_eq!(
        file_read(&old, "inside.txt", volume).as_deref(),
        Some("inside")
    );
    // Product remains disabled: the proof has no ProjectGrant implementation.
    assert!(matches!(
        pixh_project::ProjectGrant::from_native_selection(
            1,
            pixh_project::CurrentWorkspace {
                workspace_id: 1,
                workspace_epoch: 1,
                revision: 0
            },
            &project
        ),
        Err(pixh_project::Error::UnsupportedPlatform)
    ));
    drop((replacement, old, nested, hard, root));
    drop(junction);
}

#[cfg(feature = "private-windows-project-rehearsal")]
#[path = "support/windows_project_rehearsal.rs"]
mod chain_rehearsal;
