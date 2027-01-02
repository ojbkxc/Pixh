//! Internal Windows NTFS read/list kernel. Feature-gated rehearsal and
//! private owned-anchor adapter only; ordinary ProjectGrant is unsupported.
//! The caller must still supply independently authorized native custody.
//! No arbitrary path canonicalization, write, filesystem mutation or OS policy.
use std::{
    ffi::c_void,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};

pub(crate) type Handle = *mut c_void;
const FILE_READ_DATA: u32 = 1;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_OPEN: u32 = 1;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
pub(crate) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub(crate) const FILE_TYPE_DISK: u32 = 1;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const STATUS_PENDING: i32 = 0x103;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: Handle,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_quality_of_service: *mut c_void,
}

// IO_STATUS_BLOCK first field is a union of NTSTATUS and PVOID, followed
// by ULONG_PTR Information. Never interpret the inactive union member.
#[repr(C)]
union StatusOrPointer {
    status: i32,
    pointer: *mut c_void,
}
#[repr(C)]
struct IoStatusBlock {
    status: StatusOrPointer,
    information: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct FileAttributeTagInfo {
    pub(crate) attributes: u32,
    pub(crate) tag: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct FileStandardInfo {
    pub(crate) allocation_size: i64,
    pub(crate) end_of_file: i64,
    pub(crate) links: u32,
    pub(crate) delete_pending: u8,
    pub(crate) directory: u8,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileIdInfo {
    pub(crate) volume: u64,
    pub(crate) id: [u8; 16],
}
const _: () = {
    assert!(size_of::<FileAttributeTagInfo>() == 8);
    assert!(size_of::<FileStandardInfo>() == 24);
    assert!(size_of::<FileIdInfo>() == 24);
    assert!(size_of::<IoStatusBlock>() == 2 * size_of::<usize>());
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(
        handle: *mut Handle,
        access: u32,
        attributes: *mut ObjectAttributes,
        status: *mut IoStatusBlock,
        allocation: *const i64,
        file_attributes: u32,
        sharing: u32,
        disposition: u32,
        options: u32,
        ea_buffer: *const c_void,
        ea_length: u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn GetFileInformationByHandleEx(
        handle: Handle,
        class: i32,
        output: *mut c_void,
        size: u32,
    ) -> i32;
    pub(crate) fn GetFileType(handle: Handle) -> u32;
    pub(crate) fn GetVolumeInformationByHandleW(
        handle: Handle,
        volume_name: *mut u16,
        volume_name_size: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_name_size: u32,
    ) -> i32;
}

pub(crate) fn native_open(
    parent: Option<&OwnedHandle>,
    name: Vec<u16>,
    data: bool,
) -> std::result::Result<OwnedHandle, i32> {
    native_open_with_control(parent, name, data, false)
}

pub(crate) fn native_open_with_control(
    parent: Option<&OwnedHandle>,
    mut name: Vec<u16>,
    data: bool,
    read_control: bool,
) -> std::result::Result<OwnedHandle, i32> {
    assert!(!name.contains(&0));
    let length = u16::try_from(name.len() * 2).unwrap();
    let mut name = UnicodeString {
        length,
        maximum_length: length,
        buffer: name.as_mut_ptr(),
    };
    let mut attrs = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: parent.map_or(null_mut(), |h| h.as_raw_handle()),
        object_name: &mut name,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: null_mut(),
        security_quality_of_service: null_mut(),
    };
    let mut raw: Handle = null_mut();
    let mut status = IoStatusBlock {
        status: StatusOrPointer {
            pointer: null_mut(),
        },
        information: 0,
    };
    // Synchronous relative open; no create/write rights and no directory
    // option combination that the published user-mode contract omits.
    let result = unsafe {
        NtCreateFile(
            &mut raw,
            FILE_READ_ATTRIBUTES
                | SYNCHRONIZE
                | if data { FILE_READ_DATA } else { 0 }
                | if read_control { 0x20000 } else { 0 },
            &mut attrs,
            &mut status,
            null(),
            0,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
            null(),
            0,
        )
    };
    assert_ne!(result, STATUS_PENDING, "synchronous API returned pending");
    if result < 0 {
        return Err(result);
    }
    assert!(
        !raw.is_null() && raw as isize != -1,
        "invalid successful handle"
    );
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

pub(crate) fn component(name: &str) -> Option<Vec<u16>> {
    // Narrow test vocabulary only, not the production crate path policy.
    if name.is_empty()
        || name.len() > 64
        || name.starts_with('.')
        || name.ends_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || ["CON", "PRN", "AUX", "NUL", "COM1", "LPT1"]
            .iter()
            .any(|x| name.split('.').next().unwrap().eq_ignore_ascii_case(x))
    {
        None
    } else {
        Some(name.encode_utf16().collect())
    }
}
#[cfg(feature = "private-windows-project-rehearsal")]
pub(crate) mod read_list {
    use super::*;
    use std::{
        collections::BTreeSet,
        fs::File,
        io::{self, Read},
        mem::{MaybeUninit, offset_of},
    };

    pub(crate) const MAX_READ: usize = pixh_project::MAX_TEXT_BYTES;
    pub(crate) const MAX_LIST: usize = pixh_project::MAX_LIST_ENTRIES;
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
    pub(crate) enum Refusal {
        Path,
        Unsafe,
        Changed,
        Unavailable,
        TooLarge,
        TooMany,
        NonText,
    }
    pub(crate) type Result<T> = std::result::Result<T, Refusal>;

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

    pub(crate) fn file_identity(h: &OwnedHandle) -> Result<FileIdInfo> {
        query(h, 18)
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
        let i = file_identity(h)?;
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

    // Metadata-only custody walk through the native app-data ancestors.
    // Windows AppData is commonly hidden; this exception never applies to
    // a granted root or any listing/read target. No reparse, device, remote,
    // offline/recall, pending-delete or non-directory handle is accepted.
    pub(crate) fn native_ancestor_identity(h: &OwnedHandle, volume: u64) -> Result<FileIdInfo> {
        let t: FileAttributeTagInfo = query(h, 9)?;
        let s: FileStandardInfo = query(h, 1)?;
        let i = file_identity(h)?;
        let b: FileBasicInfo = query(h, 0)?;
        if unsafe { GetFileType(h.as_raw_handle()) } != FILE_TYPE_DISK
            || t.attributes & (REJECT_ATTRIBUTES & !(FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM))
                != 0
            || t.attributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || t.tag != 0
            || t.attributes != b.attributes
            || i.volume != volume
            || i.id == [0; 16]
            || s.directory != 1
            || s.delete_pending != 0
        {
            return Err(Refusal::Unsafe);
        }
        Ok(i)
    }

    // Deliberately narrower than cross-platform product vocabulary: fixture names
    // are ASCII and only known non-secret names, no DOS device/extension aliases.
    pub(crate) fn path_component(name: &str) -> Result<Vec<u16>> {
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
    fn relative(
        parent: &OwnedHandle,
        name: &str,
        data: bool,
        checked: bool,
    ) -> Result<OwnedHandle> {
        let path = path_component(name)?;
        if checked {
            native_open_with_control(Some(parent), path, data, true)
        } else {
            native_open(Some(parent), path, data)
        }
        .map_err(|_| Refusal::Unavailable)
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

    /// Sealed by crate-private constructors. The existing fixture has no
    /// policy; the scoped owned grant must check actual owner/DACL on every
    /// handle, including reopened data, before and after content/metadata IO.
    pub(crate) trait CustodyPolicy: Send + Sync {
        fn verify(&self, handle: &OwnedHandle, anchor: bool) -> Result<()>;
    }

    fn checked_stamp(
        h: &OwnedHandle,
        volume: u64,
        policy: Option<&dyn CustodyPolicy>,
        anchor: bool,
    ) -> Result<Stamp> {
        let before = stamp(h, volume)?;
        if let Some(policy) = policy {
            policy.verify(h, anchor)?;
            if stamp(h, volume)? != before {
                return Err(Refusal::Changed);
            }
        }
        Ok(before)
    }

    pub(crate) fn verify_owned_anchor(
        h: &OwnedHandle,
        volume: u64,
        policy: Option<&dyn CustodyPolicy>,
    ) -> Result<FileIdInfo> {
        let observed = checked_stamp(h, volume, policy, true)?;
        if !observed.directory {
            return Err(Refusal::Unsafe);
        }
        Ok(observed.id)
    }

    struct Held {
        h: OwnedHandle,
        stamp: Stamp,
    }
    // Internal read/list kernel only. The disposable feasibility test and
    // private ACL-checked adapter hold separately authorized native anchors.
    // No arbitrary path constructor, no product ProjectGrant or consent edge.
    pub(crate) struct ReadOnlyRoot {
        anchor: OwnedHandle,
        anchor_id: FileIdInfo,
        root: Held,
        volume: u64,
        root_name: String,
        custody: Option<Box<dyn CustodyPolicy>>,
    }
    impl ReadOnlyRoot {
        pub(crate) fn from_held_anchor(
            anchor: OwnedHandle,
            root_name: &str,
            volume: u64,
            custody: Option<Box<dyn CustodyPolicy>>,
        ) -> Result<Self> {
            let anchor_id = verify_owned_anchor(&anchor, volume, custody.as_deref())?;
            let h = relative(&anchor, root_name, false, custody.is_some())?;
            let s = checked_stamp(&h, volume, custody.as_deref(), false)?;
            if !s.directory {
                return Err(Refusal::Unsafe);
            }
            let result = Self {
                anchor,
                anchor_id,
                root: Held { h, stamp: s },
                volume,
                root_name: root_name.to_owned(),
                custody,
            };
            result.check_root()?;
            Ok(result)
        }
        fn checked(&self, h: &OwnedHandle) -> Result<Stamp> {
            checked_stamp(h, self.volume, self.custody.as_deref(), false)
        }
        fn relative(&self, parent: &OwnedHandle, name: &str, data: bool) -> Result<OwnedHandle> {
            relative(parent, name, data, self.custody.is_some())
        }
        pub(crate) fn check_root(&self) -> Result<()> {
            let anchor = checked_stamp(&self.anchor, self.volume, self.custody.as_deref(), true)?;
            let root = self.checked(&self.root.h)?;
            if !anchor.directory
                || !root.directory
                || anchor.id != self.anchor_id
                || root.id != self.root.stamp.id
            {
                return Err(Refusal::Changed);
            }
            let h = self
                .relative(&self.anchor, &self.root_name, false)
                .map_err(|_| Refusal::Changed)?;
            let current = self.checked(&h)?;
            if !current.directory || current.id != self.root.stamp.id {
                return Err(Refusal::Changed);
            }
            if checked_stamp(&self.anchor, self.volume, self.custody.as_deref(), true)?.id
                != self.anchor_id
            {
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
                let h = self.relative(parent, name, false)?;
                let s = self.checked(&h)?;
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
                let h = self
                    .relative(parent, name, false)
                    .map_err(|_| Refusal::Changed)?;
                let now = self.checked(&h).map_err(|_| Refusal::Changed)?;
                let retained = self.checked(&old.h).map_err(|_| Refusal::Changed)?;
                if now != old.stamp || retained != old.stamp {
                    return Err(Refusal::Changed);
                }
                fresh.push(h);
            }
            self.check_root().map_err(|_| Refusal::Changed)
        }
        pub(crate) fn read(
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
            let data = self.relative(parent, parts.last().ok_or(Refusal::Path)?, true)?;
            if self.checked(&data)? != leaf.stamp {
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
            if self.checked(&data)? != leaf.stamp || bytes.len() as i64 != leaf.stamp.length {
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
        pub(crate) fn list(&self, parts: &[&str]) -> Result<(Vec<pixh_project::Entry>, usize)> {
            let held = self.chain(parts, true)?;
            let dir = held.last().unwrap_or(&self.root);
            let (parent, name) = if parts.is_empty() {
                (&self.anchor, self.root_name.as_str())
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
            let cursor = self.relative(parent, name, true)?;
            let cursor_stamp = self.checked(&cursor)?;
            let dir_stamp = self.checked(&dir.h)?;
            if cursor_stamp != dir_stamp || !cursor_stamp.directory {
                return Err(Refusal::Changed);
            }
            self.revalidate(parts, &held)?;
            let names = enumerate(&cursor)?;
            let mut allowed = Vec::new();
            let mut confirmed = Vec::new();
            let mut excluded = 0;
            let mut seen = BTreeSet::new();
            for (name, id, attributes, tag) in names {
                if name == "." || name == ".." {
                    continue;
                }
                if !seen.insert(name.to_ascii_lowercase()) {
                    return Err(Refusal::Changed);
                }
                if path_component(&name).is_err() || attributes & REJECT_ATTRIBUTES != 0 || tag != 0
                {
                    excluded += 1;
                    continue;
                }
                // Re-open by the enumerated single name; never trust listing
                // metadata alone. Disappeared/changed entries fail whole list.
                let h = self
                    .relative(&dir.h, &name, false)
                    .map_err(|_| Refusal::Changed)?;
                match self.checked(&h) {
                    Ok(s) if s.id.id == id && s.attributes == attributes => {
                        if allowed.len() >= MAX_LIST {
                            return Err(Refusal::TooMany);
                        }
                        confirmed.push((name.clone(), Held { h, stamp: s }));
                        allowed.push(pixh_project::Entry {
                            name,
                            kind: if s.directory {
                                pixh_project::EntryKind::Directory
                            } else {
                                pixh_project::EntryKind::File
                            },
                            bytes: if s.directory {
                                None
                            } else {
                                Some(s.length as u64)
                            },
                        });
                    }
                    Err(Refusal::Unsafe) => excluded += 1,
                    _ => return Err(Refusal::Changed),
                }
            }
            if self.checked(&cursor)? != cursor_stamp || self.checked(&dir.h)? != dir_stamp {
                return Err(Refusal::Changed);
            }
            self.revalidate(parts, &held)?;
            // Returning typed entry metadata requires the same currently
            // permitted child identity; don't assume a directory timestamp
            // covers security-descriptor changes on individual entries.
            for (name, old) in &confirmed {
                let reopened = self
                    .relative(&dir.h, name, false)
                    .map_err(|_| Refusal::Changed)?;
                if self.checked(&reopened).map_err(|_| Refusal::Changed)? != old.stamp
                    || self.checked(&old.h).map_err(|_| Refusal::Changed)? != old.stamp
                {
                    return Err(Refusal::Changed);
                }
            }
            if self.checked(&cursor)? != cursor_stamp || self.checked(&dir.h)? != dir_stamp {
                return Err(Refusal::Changed);
            }
            self.revalidate(parts, &held)?;
            allowed.sort_by(|left, right| left.name.cmp(&right.name));
            Ok((allowed, excluded))
        }
    }

    pub(crate) type Item = (String, [u8; 16], u32, u32);
    pub(crate) fn parse_batch(bytes: &[u8], items: &mut Vec<Item>) -> Result<()> {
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
}
