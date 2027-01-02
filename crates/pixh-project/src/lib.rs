//! Original, read-only native project authority. No renderer path grants,
//! persistence, writes, execution, network, attachment upload, or hidden retry.
//! Linux implementation uses actual kernel handle-relative containment.
//! Other platforms are refused until equivalent native custody is implemented.
use std::path::Path;

mod search;
pub use search::{
    MAX_EXCERPT_BYTES, MAX_SEARCH_DEPTH, MAX_SEARCH_FILES, MAX_SEARCH_MATCHES,
    MAX_SEARCH_QUERY_BYTES, SearchMatch, SearchQuery, SearchReport,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::ProtectedRootPolicy;
#[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
mod grant_custody;
#[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
pub use grant_custody::{ProjectGrantCustody, ProjectGrantUse};
#[cfg(all(target_os = "linux", feature = "private-linux-project-read-fixture"))]
pub use linux::owned_read_fixture::{FIXTURE_PROJECT_TEXT, OwnedProjectReadFixture};
#[cfg(all(target_os = "linux", feature = "private-linux-project-product-fixture"))]
pub use linux::owned_read_fixture::{OwnedProductCustodyFixture, OwnedProductGrantFixture};
#[cfg(all(target_os = "macos", feature = "native-macos-project-core"))]
mod darwin_rehearsal;
#[cfg(all(target_os = "macos", feature = "native-macos-project-core"))]
pub use darwin_rehearsal::{
    DarwinMetadataDescriptor, DarwinMetadataSession, DarwinProjectCandidate, DarwinProjectGrant,
    DarwinProtectedRootPolicy,
};

#[cfg(all(target_os = "windows", feature = "private-windows-project-rehearsal"))]
extern crate self as pixh_project;
#[cfg(all(target_os = "windows", feature = "private-windows-project-rehearsal"))]
mod windows_ntfs;
#[cfg(all(target_os = "windows", feature = "private-windows-project-rehearsal"))]
mod windows_owned_grant;
#[cfg(all(target_os = "windows", feature = "private-windows-project-rehearsal"))]
#[doc(hidden)]
pub use windows_owned_grant::{
    WindowsOwnedAnchor, WindowsOwnedGrant, WindowsPendingGrant, WindowsProjectsArea,
};

pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub const MAX_PATH_COMPONENTS: usize = 16;
pub const MAX_PATH_BYTES: usize = 2048;
pub const MAX_LIST_ENTRIES: usize = 256;
#[cfg(any(
    target_os = "linux",
    all(target_os = "macos", feature = "native-macos-project-core")
))]
const MAX_SCAN_ENTRIES: usize = 4096;
const MAX_REVISION: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidScope,
    ScopeMismatch,
    InvalidPath,
    UnsafePath,
    NotDirectory,
    NotTextFile,
    TooLarge,
    TooManyEntries,
    Changed,
    NonText,
    Unavailable,
    UnsupportedPlatform,
}

/// Actual selected scope acquired from the one native catalog actor. The
/// native host must construct this from a fresh authoritative snapshot; a
/// renderer DTO cannot supply the trusted value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrentWorkspace {
    pub workspace_id: u64,
    pub workspace_epoch: u64,
    pub revision: u64,
}

/// Renderer-supplied identifiers, parsed by the host from canonical decimal
/// strings for grant/workspace/epoch, and an exact safe-number revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessRequest {
    pub grant_id: u64,
    pub workspace_id: u64,
    pub workspace_epoch: u64,
    pub expected_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    grant_id: u64,
    workspace_id: u64,
    workspace_epoch: u64,
    #[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
    acquired_revision: u64,
}

impl Binding {
    fn new(grant_id: u64, selected: CurrentWorkspace) -> Result<Self, Error> {
        if grant_id == 0
            || selected.workspace_id == 0
            || selected.workspace_epoch == 0
            || selected.revision > MAX_REVISION
        {
            return Err(Error::InvalidScope);
        }
        Ok(Self {
            grant_id,
            workspace_id: selected.workspace_id,
            workspace_epoch: selected.workspace_epoch,
            #[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
            acquired_revision: selected.revision,
        })
    }

    #[cfg(any(
        target_os = "linux",
        test,
        all(target_os = "macos", feature = "native-macos-project-core"),
        all(target_os = "windows", feature = "private-windows-project-rehearsal")
    ))]
    fn check(self, selected: CurrentWorkspace, request: AccessRequest) -> Result<(), Error> {
        if selected.revision > MAX_REVISION || request.expected_revision > MAX_REVISION {
            return Err(Error::InvalidScope);
        }
        if selected.workspace_id != self.workspace_id
            || selected.workspace_epoch != self.workspace_epoch
            || request.workspace_id != self.workspace_id
            || request.workspace_epoch != self.workspace_epoch
            || request.grant_id != self.grant_id
            || request.expected_revision != selected.revision
        {
            return Err(Error::ScopeMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// A validated relative component only, never a native absolute path.
    pub name: String,
    pub kind: EntryKind,
    /// Files only; directories have no meaningful byte length.
    pub bytes: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DirectoryListing {
    pub entries: Vec<Entry>,
    /// Entries refused by this deliberately conservative first read-only
    /// policy. Names of excluded targets are never returned.
    pub excluded: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextFile {
    pub bytes: usize,
    pub text: String,
}

/// Linux-only native project grant. Non-clone, nonpersistent and revoked
/// when dropped. A scope/revision check is mandatory for every read/list.
/// The app owns it in the selected workspace session; the renderer receives
/// only grant_id, never this object, the root path, or a file descriptor.
pub struct ProjectGrant {
    #[cfg(target_os = "linux")]
    binding: Binding,
    #[cfg(target_os = "linux")]
    root: linux::Root,
    #[cfg(not(target_os = "linux"))]
    _unavailable: std::convert::Infallible,
}

/// A move-only, native-only observation of the already owned protected
/// directory handle and exact current workspace. Not a path, tool permit,
/// serialized credential, or proof that the chosen path still resolves to
/// this handle. Future actual IO must still run the full protected root
/// revalidation and its separate native consent/admission.
#[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
pub struct LiveGrantObservation<'a> {
    _grant: &'a ProjectGrant,
    scope: CurrentWorkspace,
    grant_id: u64,
    acquired_revision: u64,
    scope_sha256: [u8; 32],
}

#[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
impl LiveGrantObservation<'_> {
    pub fn current_scope(&self) -> CurrentWorkspace {
        self.scope
    }

    pub fn grant_id(&self) -> u64 {
        self.grant_id
    }

    pub fn acquired_revision(&self) -> u64 {
        self.acquired_revision
    }

    pub fn scope_sha256(&self) -> [u8; 32] {
        self.scope_sha256
    }
}

// Candidate canonical historical digest, not a durable tag23 mapping.
// Fixed-width little-endian fields; no raw selected path or current actor
// revision in this stable scope digest. Only the immutable acquisition
// revision and the actual root handle identity enter it.
#[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
fn live_scope_digest(binding: Binding, owned_identity: [u8; 28]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"PIXH-live-project-grant-scope-v1\0");
    for field in [
        binding.workspace_id,
        binding.workspace_epoch,
        binding.grant_id,
        binding.acquired_revision,
    ] {
        hash.update(field.to_le_bytes());
    }
    hash.update(owned_identity);
    hash.finalize().into()
}

impl ProjectGrant {
    /// Trusted host entry point, NOT a renderer command. Call only with the
    /// exact path chosen in a genuine native OS folder picker and separately
    /// approved by the human; recheck selected workspace+epoch+revision
    /// after its dialog. Host must reject broad home/system selections, use
    /// unique session grant IDs and drop on revoke/restart. This constructor
    /// never accepts a renderer-supplied approval boolean.
    pub fn from_native_selection(
        grant_id: u64,
        selected: CurrentWorkspace,
        selected_path: &Path,
    ) -> Result<Self, Error> {
        let binding = Binding::new(grant_id, selected)?;
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                binding,
                root: linux::Root::open(selected_path)?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                binding.grant_id,
                binding.workspace_id,
                binding.workspace_epoch,
                selected_path,
            );
            Err(Error::UnsupportedPlatform)
        }
    }

    /// Acquire a candidate BEFORE the separate native affirmative consent.
    /// The caller must not expose a candidate or any operation on it until
    /// the exact identity and selected workspace have been revalidated.
    #[cfg(target_os = "linux")]
    pub fn from_protected_native_candidate(
        grant_id: u64,
        selected: CurrentWorkspace,
        path: &Path,
        policy: std::sync::Arc<ProtectedRootPolicy>,
    ) -> Result<Self, Error> {
        Ok(Self {
            binding: Binding::new(grant_id, selected)?,
            root: linux::Root::open_protected(path, policy)?,
        })
    }

    #[cfg(target_os = "linux")]
    pub fn revalidate_native_candidate(&self) -> Result<(), Error> {
        self.root.check_root()
    }

    /// Native-owner-only metadata observation. The protected candidate's
    /// acquisition revision was retained at creation; the native host must
    /// additionally prove this object became the actual active grant after
    /// affirmative native approval at that same revision. A historical record
    /// cannot construct this observation. No path re-open or content read.
    #[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
    pub fn observe_live_protected_scope(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
    ) -> Result<LiveGrantObservation<'_>, Error> {
        self.binding.check(selected, request)?;
        if self.binding.acquired_revision == 0 || self.binding.acquired_revision > selected.revision
        {
            return Err(Error::InvalidScope);
        }
        let identity = self.root.live_protected_identity()?;
        Ok(LiveGrantObservation {
            _grant: self,
            scope: selected,
            grant_id: self.binding.grant_id,
            acquired_revision: self.binding.acquired_revision,
            scope_sha256: live_scope_digest(self.binding, identity),
        })
    }

    pub fn list(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
    ) -> Result<DirectoryListing, Error> {
        #[cfg(target_os = "linux")]
        {
            self.binding.check(selected, request)?;
            validate_relative(components, true)?;
            self.root.list(components)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (selected, request, components);
            Err(Error::UnsupportedPlatform)
        }
    }

    /// Strictly narrower native read using the same existing grant and
    /// full root/path revalidation. Not a tool admission or permission;
    /// the future native owner must independently prove the committed
    /// one-shot admission before invoking this bounded kernel operation.
    #[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
    pub fn read_text_bounded(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
        max_bytes: usize,
    ) -> Result<TextFile, Error> {
        self.binding.check(selected, request)?;
        self.root.live_protected_identity()?;
        validate_relative(components, false)?;
        self.root.read_text_bounded(components, max_bytes)
    }

    pub fn read_text(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        components: &[String],
    ) -> Result<TextFile, Error> {
        #[cfg(target_os = "linux")]
        {
            self.binding.check(selected, request)?;
            validate_relative(components, false)?;
            self.root.read_text(components)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (selected, request, components);
            Err(Error::UnsupportedPlatform)
        }
    }

    pub fn search_text(
        &self,
        selected: CurrentWorkspace,
        request: AccessRequest,
        root_components: &[&str],
        query: &SearchQuery,
    ) -> Result<SearchReport, Error> {
        #[cfg(target_os = "linux")]
        {
            self.binding.check(selected, request)?;
            query.validate()?;
            let owned: Vec<String> = root_components.iter().map(|s| (*s).to_owned()).collect();
            validate_relative(&owned, true)?;
            self.root.search_text(&owned, query)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (selected, request, root_components, query);
            Err(Error::UnsupportedPlatform)
        }
    }
}

/// Conservative cross-platform path vocabulary. Not a content secret
/// classifier. Excludes hidden/system/likely credential files in this first
/// product slice; never implies remaining file contents are safe to upload.
#[cfg(any(
    target_os = "linux",
    test,
    all(target_os = "macos", feature = "native-macos-project-core"),
    all(target_os = "windows", feature = "private-windows-project-rehearsal")
))]
fn valid_component(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || name.trim() != name
        || name.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '*' | '?' | '<' | '>' | '|' | '"'
                        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}' | '\u{feff}'
                )
        })
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.']);
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    if matches!(
        stem,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "conin$"
            | "conout$"
            | "credentials"
            | "credential"
            | "secrets"
            | "secret"
            | "passwords"
            | "password"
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
    {
        return false;
    }
    // Reserve Windows device names across platforms, including superscript
    // device aliases, even though Linux would accept them as ordinary names.
    if let Some(suffix) = stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"))
        && matches!(
            suffix,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    {
        return false;
    }
    true
}

#[cfg(any(
    target_os = "linux",
    test,
    all(target_os = "macos", feature = "native-macos-project-core"),
    all(target_os = "windows", feature = "private-windows-project-rehearsal")
))]
fn validate_relative(components: &[String], allow_empty: bool) -> Result<(), Error> {
    if (!allow_empty && components.is_empty())
        || components.len() > MAX_PATH_COMPONENTS
        || components.iter().any(|name| !valid_component(name))
    {
        return Err(Error::InvalidPath);
    }
    let bytes = components
        .iter()
        .try_fold(components.len().saturating_sub(1), |n, component| {
            n.checked_add(component.len())
        })
        .ok_or(Error::InvalidPath)?;
    if bytes > MAX_PATH_BYTES {
        return Err(Error::InvalidPath);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_scope_revision_and_nonzero_native_identity() {
        let current = CurrentWorkspace {
            workspace_id: 4,
            workspace_epoch: 7,
            revision: 8,
        };
        let request = AccessRequest {
            grant_id: 2,
            workspace_id: 4,
            workspace_epoch: 7,
            expected_revision: 8,
        };
        let binding = Binding::new(2, current).unwrap();
        assert_eq!(binding.check(current, request), Ok(()));
        for bad in [
            AccessRequest {
                grant_id: 1,
                ..request
            },
            AccessRequest {
                workspace_id: 3,
                ..request
            },
            AccessRequest {
                workspace_epoch: 6,
                ..request
            },
            AccessRequest {
                expected_revision: 9,
                ..request
            },
        ] {
            assert_eq!(binding.check(current, bad), Err(Error::ScopeMismatch));
        }
        assert_eq!(
            binding.check(
                CurrentWorkspace {
                    workspace_id: 5,
                    ..current
                },
                request
            ),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            binding.check(
                CurrentWorkspace {
                    revision: 9,
                    ..current
                },
                request
            ),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(Binding::new(0, current), Err(Error::InvalidScope));
        assert_eq!(
            Binding::new(
                2,
                CurrentWorkspace {
                    revision: MAX_REVISION + 1,
                    ..current
                }
            ),
            Err(Error::InvalidScope)
        );
    }

    #[test]
    fn refuses_path_escape_hidden_devices_credentials_and_bounds() {
        for bad in [
            "",
            ".",
            "..",
            "/tmp",
            "a/b",
            "a\\b",
            "C:drive",
            "file:ads",
            "NUL.txt",
            "CON .txt",
            "COM1",
            "LPT².txt",
            ".env",
            ".git",
            "id_rsa",
            "secrets.json",
            "credentials",
            "tls.pem",
            "foo.",
            "foo ",
            "bad\u{202e}name",
            "line\nname",
            "x\0y",
        ] {
            assert!(!valid_component(bad), "invalid component accepted");
        }
        for good in ["src", "README.md", "文件.txt", "main.rs", "a b.txt"] {
            assert!(valid_component(good));
        }
        assert!(!valid_component(&"x".repeat(256)));
        assert_eq!(validate_relative(&[], true), Ok(()));
        assert_eq!(validate_relative(&[], false), Err(Error::InvalidPath));
        assert_eq!(
            validate_relative(&vec!["a".into(); MAX_PATH_COMPONENTS + 1], true),
            Err(Error::InvalidPath)
        );
        assert_eq!(
            validate_relative(&vec!["a".repeat(255); MAX_PATH_COMPONENTS], true),
            Err(Error::InvalidPath)
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platform_has_no_grant() {
        let selected = CurrentWorkspace {
            workspace_id: 1,
            workspace_epoch: 1,
            revision: 0,
        };
        assert!(matches!(
            ProjectGrant::from_native_selection(1, selected, Path::new("not accessed")),
            Err(Error::UnsupportedPlatform)
        ));
    }
    #[cfg(all(target_os = "linux", feature = "live-grant-observation"))]
    #[test]
    fn live_scope_digest_exact_fixed_width_domain() {
        let binding = Binding::new(
            2,
            CurrentWorkspace {
                workspace_id: 4,
                workspace_epoch: 7,
                revision: 8,
            },
        )
        .unwrap();
        let identity = std::array::from_fn(|i| (i + 1) as u8);
        let exact = [
            0xe5, 0x89, 0xb2, 0x60, 0x2b, 0x16, 0x78, 0x63, 0xee, 0x33, 0x09, 0xf4, 0x11, 0x52,
            0x09, 0x83, 0x37, 0xb5, 0x8f, 0x1b, 0x4e, 0xd6, 0x40, 0xa5, 0x08, 0x00, 0x49, 0xfa,
            0xf0, 0xae, 0x17, 0xeb,
        ];
        assert_eq!(live_scope_digest(binding, identity), exact);
        for changed in [
            Binding {
                grant_id: 3,
                ..binding
            },
            Binding {
                workspace_id: 9,
                ..binding
            },
            Binding {
                workspace_epoch: 8,
                ..binding
            },
            Binding {
                acquired_revision: 9,
                ..binding
            },
        ] {
            assert_ne!(live_scope_digest(changed, identity), exact);
        }
        let mut changed = identity;
        changed[0] = 0;
        assert_ne!(live_scope_digest(binding, changed), exact);
    }
}
