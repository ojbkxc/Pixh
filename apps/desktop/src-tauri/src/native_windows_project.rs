//! Private Windows native chooser/consent candidate; no IPC or default grant.
//! The real native owner must already own an independently authorized retained
//! private NTFS anchor, allocate a fresh grant ID, serialize ownership/revoke,
//! and discard the grant on close. A picker path is never filesystem authority.
use super::{
    Completion, ConsentKind, ConsentText, DIALOG_OPEN, DecisionSink, ParentValidator, parent_ready,
};
#[cfg(test)]
use super::{NativeDecision, request_dialog};
#[cfg(test)]
use pixh_project::{
    AccessRequest, DirectoryListing, TextFile, WindowsOwnedAnchor, WindowsOwnedGrant,
    WindowsPendingGrant,
};
use pixh_project::{CurrentWorkspace, Error};
#[cfg(test)]
use pixh_store::CatalogActor;
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
#[cfg(test)]
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use tauri::WebviewWindow;
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IBindCtx,
        },
        UI::Shell::{
            self, FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
            FOS_NODEREFERENCELINKS, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
            IFileOpenDialog, IShellItem, SIGDN_FILESYSPATH,
        },
    },
    core::{IUnknown, PCWSTR, PWSTR},
};

const MAX_PATH_UNITS: usize = 2048;
#[cfg(test)]
const DEADLINE: Duration = Duration::from_secs(80);
const CANCELLED: i32 = 0x800704c7u32 as i32;

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self, Error> {
        // S_OK or S_FALSE requires one balanced CoUninitialize. An existing
        // incompatible apartment refuses; never change native thread mode.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct ShellPath(PWSTR);
impl Drop for ShellPath {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.0.cast())) }
    }
}
fn selected_path(value: PWSTR) -> Result<PathBuf, Error> {
    if value.0.is_null() {
        return Err(Error::Unavailable);
    }
    let value = ShellPath(value);
    // IShellItem::GetDisplayName returns CoTaskMem-allocated NUL-terminated
    // UTF-16. Do not allow an unbounded conversion or lossy replacement.
    let mut wide = Vec::new();
    for n in 0..=MAX_PATH_UNITS {
        let unit = unsafe { *value.0.0.add(n) };
        if unit == 0 {
            let path = String::from_utf16(&wide).map_err(|_| Error::InvalidPath)?;
            return if path.is_empty() {
                Err(Error::InvalidPath)
            } else {
                Ok(PathBuf::from(path))
            };
        }
        if n == MAX_PATH_UNITS {
            return Err(Error::InvalidPath);
        }
        wide.push(unit);
    }
    Err(Error::InvalidPath)
}
fn choose_native(owner: HWND, anchor: &Path) -> Result<Option<PathBuf>, Error> {
    if owner.0.is_null() {
        return Err(Error::Unavailable);
    }
    let wide: Vec<_> = anchor.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.len() > MAX_PATH_UNITS || wide.contains(&0) {
        return Err(Error::InvalidPath);
    }
    let wide: Vec<_> = wide.into_iter().chain([0]).collect();
    // The trusted anchor already proved exact private local fixed NTFS.
    // COM is STA on the real native UI thread, and objects drop before it.
    let _apartment = Apartment::enter()?;
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None::<&IUnknown>, CLSCTX_INPROC_SERVER)
                .map_err(|_| Error::Unavailable)?;
        let flags = FOS_PICKFOLDERS
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_FILEMUSTEXIST
            | FOS_NOCHANGEDIR
            | FOS_NODEREFERENCELINKS
            | FOS_DONTADDTORECENT;
        // Replace, don't OR in unexpected default multi-select or alias options.
        dialog.SetOptions(flags).map_err(|_| Error::Unavailable)?;
        if dialog.GetOptions().map_err(|_| Error::Unavailable)? != flags {
            return Err(Error::Unavailable);
        }
        let folder: IShellItem =
            Shell::SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>)
                .map_err(|_| Error::Unavailable)?;
        dialog.SetFolder(&folder).map_err(|_| Error::Unavailable)?;
        dialog
            .SetDefaultFolder(&folder)
            .map_err(|_| Error::Unavailable)?;
        let title: Vec<_> = "Pixh - Choose an existing private project folder"
            .encode_utf16()
            .chain([0])
            .collect();
        let ok: Vec<_> = "Choose folder".encode_utf16().chain([0]).collect();
        dialog
            .SetTitle(PCWSTR(title.as_ptr()))
            .map_err(|_| Error::Unavailable)?;
        dialog
            .SetOkButtonLabel(PCWSTR(ok.as_ptr()))
            .map_err(|_| Error::Unavailable)?;
        match dialog.Show(Some(owner)) {
            Ok(()) => {}
            Err(error) if error.code().0 == CANCELLED => return Ok(None),
            Err(_) => return Err(Error::Unavailable),
        }
        // FOS_ALLOWMULTISELECT was never set; require exactly one actual
        // filesystem item. The selected path is NOT an open file handle.
        let items = dialog.GetResults().map_err(|_| Error::Unavailable)?;
        if items.GetCount().map_err(|_| Error::Unavailable)? != 1 {
            return Err(Error::InvalidPath);
        }
        let chosen = dialog.GetResult().map_err(|_| Error::Unavailable)?;
        let canonical = chosen
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|_| Error::Unavailable)?;
        selected_path(canonical).map(Some)
    }
}
pub(crate) fn request_folder(
    window: &WebviewWindow,
    anchor: PathBuf,
    validate_parent: ParentValidator,
    callback: Completion<Result<Option<PathBuf>, Error>>,
) {
    // Native model/team/folder dialogs share precisely the existing gate.
    // Modal timeout does not release the gate or synthesize a cancellation.
    if DIALOG_OPEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        callback(Err(Error::Unavailable));
        return;
    }
    let sink = DecisionSink::new(Box::new(move |result| {
        DIALOG_OPEN.store(false, Ordering::Release);
        callback(result);
    }));
    let parent = window.clone();
    let completion = sink.clone();
    if window
        .run_on_main_thread(move || {
            if !parent_ready(&parent, validate_parent) {
                completion.resolve(Err(Error::Unavailable));
                return;
            }
            let Ok(owner) = parent.hwnd() else {
                completion.resolve(Err(Error::Unavailable));
                return;
            };
            if owner.0.is_null() {
                completion.resolve(Err(Error::Unavailable));
                return;
            }
            let selected = choose_native(owner, &anchor);
            if parent.label() != "main"
                || !validate_parent(&parent)
                || !parent.is_visible().unwrap_or(false)
                || !parent.hwnd().is_ok_and(|now| now.0 == owner.0)
            {
                completion.resolve(Err(Error::Unavailable));
                return;
            }
            completion.resolve(selected);
        })
        .is_err()
    {
        sink.resolve(Err(Error::Unavailable));
    }
}
#[cfg(test)]
fn wait<T>(
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    owner: usize,
    rx: mpsc::Receiver<T>,
) -> Result<T, Error> {
    let deadline = Instant::now() + DEADLINE;
    let valid = || {
        window.label() == "main"
            && validate_parent(window)
            && window.is_visible().unwrap_or(false)
            && window.hwnd().is_ok_and(|now| now.0 as usize == owner)
            && Instant::now() < deadline
    };
    loop {
        if !valid() {
            return Err(Error::Unavailable);
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(value) if valid() => return Ok(value),
            Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Unavailable),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}
#[cfg(test)]
fn current_scope(
    actor: &CatalogActor,
    expected: CurrentWorkspace,
) -> Result<CurrentWorkspace, Error> {
    if expected.workspace_id == 0
        || expected.workspace_epoch == 0
        || expected.revision > 9_007_199_254_740_991
    {
        return Err(Error::InvalidScope);
    }
    let snapshot = actor.snapshot().map_err(|_| Error::Unavailable)?;
    let workspace = expected.workspace_id.to_string();
    let epoch = expected.workspace_epoch.to_string();
    if snapshot.schema != 1
        || snapshot.revision != expected.revision
        || snapshot.selected_workspace_id.as_deref() != Some(workspace.as_str())
    {
        return Err(Error::ScopeMismatch);
    }
    let mut rows = snapshot.workspaces.iter().filter(|row| row.id == workspace);
    if rows.next().is_none_or(|row| row.workspace_epoch != epoch) || rows.next().is_some() {
        return Err(Error::ScopeMismatch);
    }
    Ok(expected)
}
pub(crate) fn consent_text(path: &Path, scope: CurrentWorkspace) -> Option<ConsentText> {
    let path_text = path.to_str()?;
    let bytes = path_text.as_bytes();
    if !path.is_absolute() || path_text.len()>4096
        || !bytes.first().is_some_and(u8::is_ascii_alphabetic)
        || bytes.get(1..3)!=Some(b":\\")
        || path_text.chars().any(|c| c.is_control() || matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
        || scope.workspace_id==0 || scope.workspace_epoch==0 || scope.revision>9_007_199_254_740_991 {
        return None;
    }
    Some(ConsentText(
        format!(
            "Allow Pixh to list and read supported local text files in this existing private folder?\n\nFolder: {path_text}\nWorkspace: {} (epoch {}, revision {})\n\nRead-only for this workspace and session. No file changes, commands, background indexing, or upload to a model. Revoke folder access or close Pixh to end the grant.",
            scope.workspace_id, scope.workspace_epoch, scope.revision
        ),
        ConsentKind::ProjectReadOnly,
    ))
}
#[cfg(test)]
fn approve(
    window: &WebviewWindow,
    validate_parent: ParentValidator,
    owner: usize,
    pending: &WindowsPendingGrant,
    scope: CurrentWorkspace,
) -> Result<NativeDecision, Error> {
    pending.revalidate_for_native_consent(scope)?;
    let text = consent_text(pending.display_path(), scope).ok_or(Error::InvalidPath)?;
    let (tx, rx) = mpsc::sync_channel(1);
    request_dialog(
        window,
        text,
        validate_parent,
        Box::new(move |decision| {
            let _ = tx.send(decision);
        }),
    );
    wait(window, validate_parent, owner, rx)
}

// Actual local owner retains the privately approved handle, not a renderer
// capability. Recheck the same actor before and after each bounded operation
// and discard results if its selected scope/revision changes. Drop revokes.
#[cfg(test)]
struct ApprovedWindowsProject {
    grant: WindowsOwnedGrant,
}
#[cfg(test)]
impl ApprovedWindowsProject {
    fn requested(actor: &CatalogActor, request: AccessRequest) -> Result<CurrentWorkspace, Error> {
        current_scope(
            actor,
            CurrentWorkspace {
                workspace_id: request.workspace_id,
                workspace_epoch: request.workspace_epoch,
                revision: request.expected_revision,
            },
        )
    }
    fn list(
        &self,
        actor: &CatalogActor,
        request: AccessRequest,
        components: &[String],
    ) -> Result<DirectoryListing, Error> {
        let current = Self::requested(actor, request)?;
        let result = self.grant.list(current, request, components)?;
        current_scope(actor, current)?;
        Ok(result)
    }
    fn read(
        &self,
        actor: &CatalogActor,
        request: AccessRequest,
        components: &[String],
    ) -> Result<TextFile, Error> {
        let current = Self::requested(actor, request)?;
        let result = self.grant.read_text(current, request, components)?;
        current_scope(actor, current)?;
        Ok(result)
    }
}

// Native blocking owner only. Not a renderer handler, no queue/replay. The
// caller holds exclusive session custody and an unused grant ID. This function
// returns a grant only after both actual native dialogs and exact actor checks.
#[cfg(test)]
fn choose_owned(
    actor: &CatalogActor,
    expected: CurrentWorkspace,
    grant_id: u64,
    anchor: WindowsOwnedAnchor,
    window: &WebviewWindow,
    validate_parent: ParentValidator,
) -> Result<Option<ApprovedWindowsProject>, Error> {
    if grant_id == 0 || !parent_ready(window, validate_parent) {
        return Err(Error::InvalidScope);
    }
    let owner = window.hwnd().map_err(|_| Error::Unavailable)?.0 as usize;
    if owner == 0 {
        return Err(Error::Unavailable);
    }
    let current = current_scope(actor, expected)?;
    let path = anchor.picker_start_path()?;
    let (tx, rx) = mpsc::sync_channel(1);
    request_folder(
        window,
        path,
        validate_parent,
        Box::new(move |result| {
            let _ = tx.send(result);
        }),
    );
    let result = wait(window, validate_parent, owner, rx)??;
    current_scope(actor, current)?;
    let Some(selected) = result else {
        return Ok(None);
    };
    let pending = anchor.capture_native_selection(grant_id, current, &selected)?;
    current_scope(actor, current)?;
    let decision = approve(window, validate_parent, owner, &pending, current)?;
    let verified = current_scope(actor, current)?;
    match decision {
        NativeDecision::Approved => {
            let granted = pending.finish_after_native_approval(verified)?;
            current_scope(actor, current)?;
            if window.label() != "main"
                || !validate_parent(window)
                || !window.is_visible().unwrap_or(false)
                || !window.hwnd().is_ok_and(|now| now.0 as usize == owner)
            {
                return Err(Error::Unavailable);
            }
            Ok(Some(ApprovedWindowsProject { grant: granted }))
        }
        NativeDecision::Denied => Ok(None),
        NativeDecision::Unavailable => Err(Error::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_project_prompt_and_native_owner_are_distinct() {
        let scope = CurrentWorkspace {
            workspace_id: 1,
            workspace_epoch: 7,
            revision: 9,
        };
        let text = consent_text(Path::new(r"C:\Private\anchor\project"), scope).unwrap();
        assert_eq!(text.1.title(), "Pixh - Allow local project reading");
        assert!(
            text.0.contains(r"C:\Private\anchor\project")
                && text.0.contains("epoch 7, revision 9")
                && text.0.contains(
                    "No file changes, commands, background indexing, or upload to a model"
                )
        );
        assert!(consent_text(Path::new("relative"), scope).is_none());
        assert!(consent_text(Path::new(r"\\server\share\project"), scope).is_none());
        assert!(consent_text(Path::new("C:\\Private\\bad\nname"), scope).is_none());
        // This only type-checks the real native owner path; no UI or native
        // approval is fabricated on source CI.
        let _owner = choose_owned;
        let _list = ApprovedWindowsProject::list;
        let _read = ApprovedWindowsProject::read;
    }
}
