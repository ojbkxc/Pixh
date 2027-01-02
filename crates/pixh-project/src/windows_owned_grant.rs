//! Private Windows owned-anchor feasibility, not a chooser or product grant.
//! The native owner must independently authorize the held anchor and selected
//! child. Ordinary ProjectGrant remains unsupported on Windows. No path or
//! credential is returned, serialized, logged or accepted from a renderer.
use crate::{
    AccessRequest, Binding, CurrentWorkspace, DirectoryListing, Error, TextFile, valid_component,
    validate_relative,
    windows_ntfs::{
        FileIdInfo, GetVolumeInformationByHandleW, Handle, native_open, native_open_with_control,
        read_list::{
            CustodyPolicy, ReadOnlyRoot, Refusal, Result as NativeResult, file_identity,
            native_ancestor_identity, path_component, verify_owned_anchor,
        },
    },
};
use std::{
    ffi::c_void,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::Arc,
};

const TOKEN_QUERY: u32 = 8;
const TOKEN_USER: i32 = 1;
const SE_FILE_OBJECT: i32 = 1;
const OWNER_SECURITY_INFORMATION: u32 = 1;
const DACL_SECURITY_INFORMATION: u32 = 4;
const SE_DACL_PRESENT: u16 = 4;
const SE_DACL_PROTECTED: u16 = 0x1000;
const ACL_SIZE_INFORMATION: i32 = 2;
const MAX_ACES: u32 = 32;
const DRIVE_FIXED: u32 = 3;
const MAX_ANCHOR_PATH: usize = 2048;

#[repr(C)]
struct TokenUser {
    sid: *mut c_void,
    attributes: u32,
}
#[repr(C)]
struct AclSize {
    ace_count: u32,
    used: u32,
    free: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn GetFinalPathNameByHandleW(handle: Handle, path: *mut u16, len: u32, flags: u32) -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
}
#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(algorithm: Handle, output: *mut u8, len: u32, flags: u32) -> i32;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: i32,
        data: *mut c_void,
        len: u32,
        returned: *mut u32,
    ) -> i32;
    fn GetSecurityInfo(
        handle: Handle,
        object_type: i32,
        flags: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        dacl: *mut *mut c_void,
        sacl: *mut *mut c_void,
        sd: *mut *mut c_void,
    ) -> u32;
    fn GetSecurityDescriptorControl(sd: *mut c_void, control: *mut u16, revision: *mut u32) -> i32;
    fn IsValidAcl(acl: *mut c_void) -> i32;
    fn GetAclInformation(acl: *mut c_void, output: *mut c_void, len: u32, class: i32) -> i32;
    fn GetAce(acl: *mut c_void, index: u32, ace: *mut *mut c_void) -> i32;
    fn IsValidSid(sid: *const c_void) -> i32;
    fn GetLengthSid(sid: *const c_void) -> u32;
    fn EqualSid(left: *const c_void, right: *const c_void) -> i32;
}

struct Sid(Vec<u32>);
impl Sid {
    fn pointer(&self) -> *const c_void {
        self.0.as_ptr().cast()
    }
    fn matches(&self, other: *const c_void) -> bool {
        !other.is_null()
            && unsafe { IsValidSid(other) != 0 && EqualSid(self.pointer(), other) != 0 }
    }
}

// SID is byte header plus at most 15 DWORD subauthorities. Check buffer
// containment before dereferencing a returned SID, including token pointers.
fn sid_within(sid: *const c_void, base: usize, len: usize) -> NativeResult<usize> {
    let start = sid as usize;
    let end = base.checked_add(len).ok_or(Refusal::Unsafe)?;
    if start < base || start.checked_add(8).is_none_or(|n| n > end) || !start.is_multiple_of(4) {
        return Err(Refusal::Unsafe);
    }
    let count = unsafe { *sid.cast::<u8>().add(1) } as usize;
    let size = 8 + 4 * count;
    if count > 15
        || start.checked_add(size).is_none_or(|n| n > end)
        || unsafe { IsValidSid(sid) == 0 || GetLengthSid(sid) as usize != size }
    {
        return Err(Refusal::Unsafe);
    }
    Ok(size)
}

fn process_user() -> NativeResult<Sid> {
    let mut raw = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0
        || raw.is_null()
        || raw as isize == -1
    {
        return Err(Refusal::Unavailable);
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut len = 0;
    // Query bounded length, then only read the actual token's returned bytes.
    let first =
        unsafe { GetTokenInformation(token.as_raw_handle(), TOKEN_USER, null_mut(), 0, &mut len) };
    if first != 0 || len < size_of::<TokenUser>() as u32 || len > 4096 {
        return Err(Refusal::Unavailable);
    }
    let mut buffer = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    let mut returned = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TOKEN_USER,
            buffer.as_mut_ptr().cast(),
            len,
            &mut returned,
        )
    } == 0
        || returned < size_of::<TokenUser>() as u32
        || returned > len
    {
        return Err(Refusal::Unavailable);
    }
    let user = unsafe { &*buffer.as_ptr().cast::<TokenUser>() };
    let size = sid_within(user.sid, buffer.as_ptr() as usize, returned as usize)?;
    let mut sid = vec![0u32; size / 4];
    unsafe {
        std::ptr::copy_nonoverlapping(user.sid.cast::<u8>(), sid.as_mut_ptr().cast::<u8>(), size)
    };
    Ok(Sid(sid))
}

struct Descriptor(*mut c_void);
impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

fn verify_acl(handle: &OwnedHandle, user: &Sid) -> NativeResult<()> {
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut sd = Descriptor(null_mut());
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd.0,
        )
    };
    if status != 0 || sd.0.is_null() {
        return Err(Refusal::Unavailable);
    }
    let mut control = 0;
    let mut revision = 0;
    // No NULL, inherited/unprotected, foreign, deny, callback, object or
    // unsupported ACE. This is intentionally more restrictive than Windows
    // access-check semantics; unsupported ACLs simply cannot make a grant.
    if !user.matches(owner)
        || acl.is_null()
        || unsafe { IsValidAcl(acl) } == 0
        || unsafe { GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) } == 0
        || revision != 1
        || control & (SE_DACL_PRESENT | SE_DACL_PROTECTED) != (SE_DACL_PRESENT | SE_DACL_PROTECTED)
    {
        return Err(Refusal::Unsafe);
    }
    let mut size = AclSize {
        ace_count: 0,
        used: 0,
        free: 0,
    };
    if unsafe {
        GetAclInformation(
            acl,
            (&mut size as *mut AclSize).cast(),
            size_of::<AclSize>() as u32,
            ACL_SIZE_INFORMATION,
        )
    } == 0
        || size.ace_count == 0
        || size.ace_count > MAX_ACES
        || !(8..=65535).contains(&size.used)
    {
        return Err(Refusal::Unsafe);
    }
    let base = acl as usize;
    let end = base
        .checked_add(size.used as usize)
        .ok_or(Refusal::Unsafe)?;
    for index in 0..size.ace_count {
        let mut ace = null_mut();
        if unsafe { GetAce(acl, index, &mut ace) } == 0 {
            return Err(Refusal::Unsafe);
        }
        let start = ace as usize;
        if start < base.checked_add(8).ok_or(Refusal::Unsafe)?
            || start.checked_add(16).is_none_or(|n| n > end)
            || !start.is_multiple_of(4)
        {
            return Err(Refusal::Unsafe);
        }
        let p = ace.cast::<u8>();
        let (kind, flags, ace_len, mask) = unsafe {
            (
                *p,
                *p.add(1),
                u16::from_le_bytes([*p.add(2), *p.add(3)]) as usize,
                u32::from_le_bytes([*p.add(4), *p.add(5), *p.add(6), *p.add(7)]),
            )
        };
        if kind != 0
            || flags != 0
            || mask == 0
            || ace_len < 16
            || start.checked_add(ace_len).is_none_or(|n| n > end)
        {
            return Err(Refusal::Unsafe);
        }
        let sid = unsafe { p.add(8) }.cast::<c_void>();
        let len = sid_within(sid, start, ace_len)?;
        if len + 8 != ace_len || !user.matches(sid) {
            return Err(Refusal::Unsafe);
        }
    }
    Ok(())
}

fn final_local_path(anchor: &OwnedHandle) -> NativeResult<Vec<u16>> {
    let mut path = vec![0u16; MAX_ANCHOR_PATH + 1];
    let n = unsafe {
        GetFinalPathNameByHandleW(
            anchor.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        )
    } as usize;
    if n == 0 || n >= path.len() {
        return Err(Refusal::Unavailable);
    }
    path.truncate(n);
    let prefix: Vec<_> = r"\\?\".encode_utf16().collect();
    // Refuse drive root, UNC, remote/removable and ambiguous DOS devices.
    if !path.starts_with(&prefix)
        || path.len() <= 7
        || !matches!(path[4],65..=90|97..=122)
        || path[5] != 58
        || path[6] != 92
        || path.contains(&0)
    {
        return Err(Refusal::Unsafe);
    }
    let drive = [path[4], 58, 92, 0];
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return Err(Refusal::Unsafe);
    }
    Ok(path)
}

fn ntfs_volume(anchor: &OwnedHandle) -> NativeResult<u64> {
    let mut filesystem = [0u16; 32];
    if unsafe {
        GetVolumeInformationByHandleW(
            anchor.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
        || filesystem[..5] != [78, 84, 70, 83, 0]
    {
        return Err(Refusal::Unsafe);
    }
    let id = file_identity(anchor)?;
    if id.volume == 0 || id.id == [0; 16] {
        return Err(Refusal::Unsafe);
    }
    Ok(id.volume)
}

struct OwnerPolicy {
    user: Sid,
    anchor_path: Vec<u16>,
    volume: u64,
    area: Option<Arc<AreaChain>>,
}
impl CustodyPolicy for OwnerPolicy {
    fn verify(&self, handle: &OwnedHandle, anchor: bool) -> NativeResult<()> {
        if anchor
            && (final_local_path(handle)? != self.anchor_path
                || ntfs_volume(handle)? != self.volume
                || !self.user.matches(process_user()?.pointer()))
        {
            return Err(Refusal::Changed);
        }
        if anchor && let Some(area) = &self.area {
            area.revalidate()?;
        }
        verify_acl(handle, &self.user)
    }
}

fn map(error: Refusal) -> Error {
    match error {
        Refusal::Path => Error::InvalidPath,
        Refusal::Unsafe => Error::UnsafePath,
        Refusal::Changed => Error::Changed,
        Refusal::Unavailable => Error::Unavailable,
        Refusal::TooLarge => Error::TooLarge,
        Refusal::TooMany => Error::TooManyEntries,
        Refusal::NonText => Error::NonText,
    }
}

// These paths are native display/selection values only. No normalization
// of DOS aliases or selected root shortcuts, and no path-based acquisition.
fn displayed_anchor(path: &[u16]) -> Result<PathBuf, Error> {
    let prefix: Vec<_> = r"\\?\".encode_utf16().collect();
    if !path.starts_with(&prefix) || path.len() <= 7 {
        return Err(Error::UnsafePath);
    }
    let text = String::from_utf16(&path[4..]).map_err(|_| Error::InvalidPath)?;
    if text.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')){return Err(Error::InvalidPath);}
    Ok(PathBuf::from(text))
}
fn selected_child(anchor: &[u16], chosen: &Path) -> Result<String, Error> {
    let display = displayed_anchor(anchor)?;
    let parent: Vec<u16> = display.as_os_str().encode_wide().collect();
    let wide: Vec<u16> = chosen.as_os_str().encode_wide().collect();
    let prefix: Vec<_> = r"\\?\".encode_utf16().collect();
    let raw = wide.strip_prefix(prefix.as_slice()).unwrap_or(&wide);
    if raw.len() > MAX_ANCHOR_PATH
        || !raw.starts_with(&parent)
        || raw.get(parent.len()) != Some(&92)
    {
        return Err(Error::UnsafePath);
    }
    let name = String::from_utf16(&raw[parent.len() + 1..]).map_err(|_| Error::InvalidPath)?;
    if !valid_component(&name) {
        return Err(Error::InvalidPath);
    }
    path_component(&name).map_err(map)?;
    Ok(name)
}

const PROJECTS_DIRECTORY: &str = "projects";
const APP_LOCAL_DIRECTORY: &str = "com.ojbkxc.pixh";

// The OS-derived application-data directory is passed by trusted native host
// only. Do not canonicalize a pathname (which would follow reparse objects).
// Parse exact drive spelling and raw components, including legitimate Unicode
// account names. No UNC/device namespace/ADS/dot/alias/trailing-space syntax.
struct AreaRoute {
    drive: Vec<u16>,
    components: Vec<Vec<u16>>,
    expected: Vec<u16>,
}
fn native_area_route(app_root: &Path) -> NativeResult<AreaRoute> {
    let raw: Vec<_> = app_root.as_os_str().encode_wide().collect();
    let extended: Vec<_> = r"\\?\".encode_utf16().collect();
    let raw = raw.strip_prefix(extended.as_slice()).unwrap_or(&raw);
    if raw.len() > MAX_ANCHOR_PATH - 16
        || raw.len() < 4
        || !matches!(raw[0], 65..=90 | 97..=122)
        || raw[1] != 58
        || raw[2] != 92
        || raw.contains(&0)
    {
        return Err(Refusal::Unsafe);
    }
    let mut components = Vec::new();
    for part in raw[3..].split(|unit| *unit == 92) {
        let text = String::from_utf16(part).map_err(|_| Refusal::Unsafe)?;
        if part.is_empty()
            || part.len() > 255
            || text == "." || text == ".."
            || text.ends_with(['.', ' '])
            || text.chars().any(|c| c.is_control() || matches!(c, '/' | ':' | '~' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        {
            return Err(Refusal::Unsafe);
        }
        components.push(part.to_vec());
    }
    if components.len() > 24
        || components.last().map(Vec::as_slice)
            != Some(
                APP_LOCAL_DIRECTORY
                    .encode_utf16()
                    .collect::<Vec<_>>()
                    .as_slice(),
            )
    {
        return Err(Refusal::Unsafe);
    }
    let drive = [raw[0], 58, 92, 0];
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return Err(Refusal::Unsafe);
    }
    components.push(PROJECTS_DIRECTORY.encode_utf16().collect());
    let native_drive: Vec<_> = r"\??\"
        .encode_utf16()
        .chain(raw[..3].iter().copied())
        .collect();
    let expected: Vec<_> = extended
        .into_iter()
        .chain(raw.iter().copied())
        .chain([92])
        .chain(PROJECTS_DIRECTORY.encode_utf16())
        .collect();
    Ok(AreaRoute {
        drive: native_drive,
        components,
        expected,
    })
}

struct WalkedArea {
    held: Vec<OwnedHandle>,
    identity: Vec<FileIdInfo>,
    volume: u64,
}
struct AreaChain {
    drive: Vec<u16>,
    components: Vec<Vec<u16>>,
    held: Vec<OwnedHandle>,
    identity: Vec<FileIdInfo>,
    volume: u64,
    expected: Vec<u16>,
    user: Sid,
}
impl AreaChain {
    fn walk(drive: &[u16], components: &[Vec<u16>]) -> NativeResult<WalkedArea> {
        let root = native_open(None, drive.to_vec(), false).map_err(|_| Refusal::Unavailable)?;
        let volume = ntfs_volume(&root)?;
        let mut identities = vec![native_ancestor_identity(&root, volume)?];
        let mut handles = vec![root];
        for (index, name) in components.iter().enumerate() {
            let parent = handles.last().ok_or(Refusal::Unavailable)?;
            let last = index + 1 == components.len();
            let h = native_open_with_control(Some(parent), name.clone(), false, last)
                .map_err(|_| Refusal::Unavailable)?;
            let id = if last {
                verify_owned_anchor(&h, volume, None)?
            } else {
                native_ancestor_identity(&h, volume)?
            };
            handles.push(h);
            identities.push(id);
        }
        Ok(WalkedArea {
            held: handles,
            identity: identities,
            volume,
        })
    }
    fn checked_fresh(&self) -> NativeResult<Vec<OwnedHandle>> {
        let WalkedArea {
            held: fresh,
            identity: ids,
            volume,
        } = Self::walk(&self.drive, &self.components)?;
        if ids != self.identity
            || volume != self.volume
            || fresh.len() != self.held.len()
            || !self.user.matches(process_user()?.pointer())
        {
            return Err(Refusal::Changed);
        }
        for (index, old) in self.held.iter().enumerate() {
            let id = if index + 1 == self.held.len() {
                verify_owned_anchor(old, self.volume, None)?
            } else {
                native_ancestor_identity(old, self.volume)?
            };
            if id != self.identity[index] {
                return Err(Refusal::Changed);
            }
        }
        for h in [self.held.last(), fresh.last()] {
            let h = h.ok_or(Refusal::Unavailable)?;
            if final_local_path(h)? != self.expected || ntfs_volume(h)? != self.volume {
                return Err(Refusal::Changed);
            }
            verify_acl(h, &self.user)?;
        }
        Ok(fresh)
    }
    fn revalidate(&self) -> NativeResult<()> {
        self.checked_fresh().map(drop)
    }
}

/// Native-owned existing application project area. This never creates a
/// folder, changes an ACL, follows a reparse point, or accepts a renderer
/// root. The native host must supply its trusted OS app-local-data path.
/// A missing or unsuitable private area means unavailable.
pub struct WindowsProjectsArea(Arc<AreaChain>);
impl WindowsProjectsArea {
    /// Nonpersistent native random grant namespace; never renderer supplied.
    pub fn session_seed() -> Result<u64, Error> {
        let mut bytes = [0u8; 8];
        if unsafe { BCryptGenRandom(null_mut(), bytes.as_mut_ptr(), 8, 2) } != 0 {
            return Err(Error::Unavailable);
        }
        // Keep space for a session's monotonically allocated grant IDs.
        let seed = u64::from_le_bytes(bytes) & 0x7fff_ffff_ffff_ffff;
        if seed == 0 {
            return Err(Error::Unavailable);
        }
        Ok(seed)
    }
    pub fn open_existing_app_local(app_root: &Path) -> Result<Self, Error> {
        let AreaRoute {
            drive,
            components,
            expected,
        } = native_area_route(app_root).map_err(map)?;
        let WalkedArea {
            held,
            identity,
            volume,
        } = AreaChain::walk(&drive, &components).map_err(map)?;
        let area = Arc::new(AreaChain {
            drive,
            components,
            held,
            identity,
            volume,
            expected,
            user: process_user().map_err(map)?,
        });
        area.revalidate().map_err(map)?;
        Ok(Self(area))
    }
    pub fn available(&self) -> bool {
        self.0.revalidate().is_ok()
    }
    pub fn anchor(&self) -> Result<WindowsOwnedAnchor, Error> {
        let mut fresh = self.0.checked_fresh().map_err(map)?;
        let handle = fresh.pop().ok_or(Error::Unavailable)?;
        let mut anchor = WindowsOwnedAnchor::from_trusted_handle(handle)?;
        anchor.policy.area = Some(self.0.clone());
        anchor.revalidate()?;
        Ok(anchor)
    }
}

/// One native-only, pre-authorized anchor handle. Not constructed from a
/// picker path. The picker is merely a native selection of one direct child
/// in this already trusted, current-user-only private NTFS folder.
pub struct WindowsOwnedAnchor {
    handle: OwnedHandle,
    policy: OwnerPolicy,
    identity: FileIdInfo,
}
impl WindowsOwnedAnchor {
    pub fn from_trusted_handle(handle: OwnedHandle) -> Result<Self, Error> {
        let policy = OwnerPolicy {
            user: process_user().map_err(map)?,
            anchor_path: final_local_path(&handle).map_err(map)?,
            volume: ntfs_volume(&handle).map_err(map)?,
            area: None,
        };
        let identity = verify_owned_anchor(&handle, policy.volume, Some(&policy)).map_err(map)?;
        Ok(Self {
            handle,
            policy,
            identity,
        })
    }
    fn revalidate(&self) -> Result<(), Error> {
        if verify_owned_anchor(&self.handle, self.policy.volume, Some(&self.policy)).map_err(map)?
            != self.identity
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
    /// For trusted native picker initialization, not serialization or IPC.
    pub fn picker_start_path(&self) -> Result<PathBuf, Error> {
        self.revalidate()?;
        displayed_anchor(&self.policy.anchor_path)
    }
    /// The returned candidate can only be revalidated/displayed. It cannot
    /// list/read until native owner separately receives actual approval.
    pub fn capture_native_selection(
        self,
        grant_id: u64,
        selected: CurrentWorkspace,
        path: &Path,
    ) -> Result<WindowsPendingGrant, Error> {
        self.revalidate()?;
        let name = selected_child(&self.policy.anchor_path, path)?;
        let display = self.picker_start_path()?.join(&name);
        let binding = Binding::new(grant_id, selected)?;
        let root = ReadOnlyRoot::from_held_anchor(
            self.handle,
            &name,
            self.policy.volume,
            Some(Box::new(self.policy)),
        )
        .map_err(map)?;
        Ok(WindowsPendingGrant {
            grant: WindowsOwnedGrant { root, binding },
            scope: selected,
            grant_id,
            display,
        })
    }
}
/// Move-only native pending candidate. This object contains no mutable or
/// read API; the native owner must separately prove the exact OS affirmative
/// response. Calling finish is NOT proof of user consent by itself.
pub struct WindowsPendingGrant {
    grant: WindowsOwnedGrant,
    scope: CurrentWorkspace,
    grant_id: u64,
    display: PathBuf,
}
impl WindowsPendingGrant {
    pub fn display_path(&self) -> &Path {
        &self.display
    }
    pub fn revalidate_for_native_consent(&self, current: CurrentWorkspace) -> Result<(), Error> {
        if current != self.scope {
            return Err(Error::ScopeMismatch);
        }
        self.grant.revalidate_native_candidate(
            current,
            AccessRequest {
                grant_id: self.grant_id,
                workspace_id: current.workspace_id,
                workspace_epoch: current.workspace_epoch,
                expected_revision: current.revision,
            },
        )
    }
    pub fn finish_after_native_approval(
        self,
        current: CurrentWorkspace,
    ) -> Result<WindowsOwnedGrant, Error> {
        self.revalidate_for_native_consent(current)?;
        Ok(self.grant)
    }
}

/// Private held-anchor candidate; ordinary Windows ProjectGrant stays
/// unavailable. This constructor is NOT native picker/consent authority.
/// Caller must already own a trusted native anchor and approve the exact
/// child. Read-only handles must permit READ_CONTROL, and no path strings
/// are accepted for the anchor. The retained policy is checked per IO.
pub struct WindowsOwnedGrant {
    root: ReadOnlyRoot,
    binding: Binding,
}
impl WindowsOwnedGrant {
    pub fn from_owned_anchor(
        grant_id: u64,
        selected: CurrentWorkspace,
        anchor: OwnedHandle,
        root_name: &str,
    ) -> Result<Self, Error> {
        let binding = Binding::new(grant_id, selected)?;
        if !valid_component(root_name) {
            return Err(Error::InvalidPath);
        }
        let policy = OwnerPolicy {
            user: process_user().map_err(map)?,
            anchor_path: final_local_path(&anchor).map_err(map)?,
            volume: ntfs_volume(&anchor).map_err(map)?,
            area: None,
        };
        let root = ReadOnlyRoot::from_held_anchor(
            anchor,
            root_name,
            policy.volume,
            Some(Box::new(policy)),
        )
        .map_err(map)?;
        Ok(Self { root, binding })
    }
    pub fn revalidate_native_candidate(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
    ) -> Result<(), Error> {
        self.binding.check(selected, request)?;
        self.root.check_root().map_err(map)
    }
    pub fn list(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
    ) -> Result<DirectoryListing, Error> {
        self.binding.check(selected, request)?;
        validate_relative(components, true)?;
        let parts: Vec<_> = components.iter().map(String::as_str).collect();
        let (entries, excluded) = self.root.list(&parts).map_err(map)?;
        Ok(DirectoryListing { entries, excluded })
    }
    pub fn read_text(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
    ) -> Result<TextFile, Error> {
        self.binding.check(selected, request)?;
        validate_relative(components, false)?;
        let parts: Vec<_> = components.iter().map(String::as_str).collect();
        let text = self.root.read(&parts, || {}, || {}).map_err(map)?;
        Ok(TextFile {
            bytes: text.len(),
            text,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_selection_only_exact_direct_child() {
        let root: Vec<_> = r"\\?\C:\Private\anchor".encode_utf16().collect();
        for name in [r"C:\Private\anchor\child", r"\\?\C:\Private\anchor\child"] {
            assert_eq!(selected_child(&root, Path::new(name)), Ok("child".into()));
        }
        for name in [
            r"C:\Private\anchor",
            r"C:\Private\anchorElse\child",
            r"C:\Private\anchor\child\nested",
            r"C:\Private\anchor\.",
            r"C:\Private\anchor\..",
            r"C:\Private\anchor\alias~1",
            r"C:\Private\anchor\file:ads",
            r"c:\Private\anchor\child",
            r"\\server\share\child",
            r"C:/Private/anchor/child",
        ] {
            assert!(selected_child(&root, Path::new(name)).is_err());
        }
    }

    #[test]
    fn sid_bounds_and_foreign_identity_are_exact() {
        // Fixed synthetic S-1-5-18 and S-1-5-19, not the host's account SID.
        let a = Sid(vec![0x00000101, 0x05000000, 18]);
        let b = Sid(vec![0x00000101, 0x05000000, 19]);
        let len = a.0.len() * size_of::<u32>();
        let base = a.pointer() as usize;
        assert_eq!(sid_within(a.pointer(), base, len), Ok(len));
        assert_eq!(sid_within(a.pointer(), base, len - 1), Err(Refusal::Unsafe));
        assert_eq!(
            sid_within(a.pointer(), base + 1, len - 1),
            Err(Refusal::Unsafe)
        );
        assert!(a.matches(a.pointer()));
        assert!(!a.matches(b.pointer()));
        // More than 15 subauthorities must refuse before native SID read.
        let invalid = [0x00002001u32, 0, 0];
        assert_eq!(
            sid_within(
                invalid.as_ptr().cast(),
                invalid.as_ptr() as usize,
                size_of::<[u32; 3]>()
            ),
            Err(Refusal::Unsafe)
        );
    }
}
