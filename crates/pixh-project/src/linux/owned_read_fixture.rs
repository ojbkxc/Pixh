//! Fixed synthetic protected Linux project root for the private Stage A
//! rehearsal. No caller path/home, user file, production policy override,
//! local tool admission, IPC, provider, disclosure, or arbitrary IO.
use super::*;
use crate::{AccessRequest, CurrentWorkspace, LiveGrantObservation, ProjectGrant};
use std::{io::Write, sync::Arc};

pub const FIXTURE_PROJECT_TEXT: &str = "Pixh synthetic project fixture.\n";
const FIXTURE_MAX_BYTES: usize = 64 * 1024;

/// One fixed entry, created by this fixture through an owned parent fd.
/// Only directory entries with the exact recorded identity and a fixed
/// name can be removed; never scan or recursively remove unknown contents.
struct Created {
    parent: File,
    parent_id: Stamp,
    child: File,
    child_id: Stamp,
    name: CString,
    directory: bool,
}

impl Created {
    fn verify(&self) -> Result<(), Error> {
        if !self
            .parent_id
            .same_identity(Stamp::from(&metadata(&self.parent)?))
            || !self
                .child_id
                .same_identity(Stamp::from(&metadata(&self.child)?))
        {
            return Err(Error::Changed);
        }
        let current = open_relative(&self.parent, &self.name, PATH_FLAGS, CHILD_RESOLVE)?;
        let meta = metadata(&current)?;
        if !self.child_id.same_identity(Stamp::from(&meta))
            || if self.directory {
                !meta.is_dir()
            } else {
                !meta.is_file() || meta.nlink() != 1
            }
        {
            return Err(Error::Changed);
        }
        Ok(())
    }

    fn remove(self) -> Result<(), Error> {
        self.verify()?;
        let flags = if self.directory {
            libc::AT_REMOVEDIR
        } else {
            0
        };
        // SAFETY: only the exact recorded fixed child name in the held
        // exclusive scratch parent, verified above. No caller path or
        // recursive deletion. An unknown/nonempty directory is refused.
        if unsafe { libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), flags) } != 0 {
            return Err(classify(io::Error::last_os_error()));
        }
        Ok(())
    }
}

struct Scratch {
    anchor: File,
    anchor_id: Stamp,
    path: PathBuf,
    uid: u32,
    created: Vec<Created>,
    cleanup_attempted: bool,
}

fn temporary_anchor() -> Result<File, Error> {
    let filesystem = File::open("/").map_err(classify)?;
    let name = CString::new("tmp").map_err(|_| Error::Unavailable)?;
    open_relative(
        &filesystem,
        &name,
        PATH_FLAGS | libc::O_DIRECTORY,
        ROOT_RESOLVE,
    )
}

impl Scratch {
    fn new() -> Result<(Self, File), Error> {
        // No environment-controlled temp path and no root UID fallback.
        let uid = unsafe { libc::geteuid() };
        if uid == 0 || uid != unsafe { libc::getuid() } {
            return Err(Error::UnsafePath);
        }
        let anchor = temporary_anchor()?;
        let meta = metadata(&anchor)?;
        if !meta.is_dir()
            || !((meta.uid() == uid && meta.mode() & 0o022 == 0)
                || (meta.uid() == 0 && meta.mode() & libc::S_ISVTX != 0))
        {
            return Err(Error::UnsafePath);
        }
        let seed = ProtectedRootPolicy::session_seed()?;
        let root_name = format!("pixh-private-stage-a-{}-{seed:016x}", std::process::id());
        let path = Path::new("/tmp").join(&root_name);
        let anchor_id = Stamp::from(&meta);
        let mut scratch = Self {
            anchor: anchor.try_clone().map_err(classify)?,
            anchor_id,
            path,
            uid,
            created: Vec::with_capacity(10),
            cleanup_attempted: false,
        };
        let dir = scratch.mkdir(&anchor, &root_name)?;
        Ok((scratch, dir))
    }

    fn remember(
        &mut self,
        parent: &File,
        name: CString,
        child: &File,
        directory: bool,
    ) -> Result<(), Error> {
        let meta = metadata(child)?;
        if meta.uid() != self.uid
            || (directory && (!meta.is_dir() || meta.mode() & 0o777 != 0o700))
            || (!directory
                && (!meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o777 != 0o600))
        {
            return Err(Error::UnsafePath);
        }
        self.created.push(Created {
            parent: parent.try_clone().map_err(classify)?,
            parent_id: Stamp::from(&metadata(parent)?),
            child: child.try_clone().map_err(classify)?,
            child_id: Stamp::from(&meta),
            name,
            directory,
        });
        Ok(())
    }

    fn mkdir(&mut self, parent: &File, name: &str) -> Result<File, Error> {
        let name = CString::new(name).map_err(|_| Error::Unavailable)?;
        // SAFETY: fixed native fixture component, held parent, exclusive
        // mkdir. Existing names are never adopted or removed.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
            return Err(classify(io::Error::last_os_error()));
        }
        let child = open_relative(parent, &name, PATH_FLAGS | libc::O_DIRECTORY, CHILD_RESOLVE)?;
        self.remember(parent, name, &child, true)?;
        Ok(child)
    }

    fn write_fixture(&mut self, parent: &File) -> Result<(), Error> {
        let name = CString::new("fixture.txt").map_err(|_| Error::Unavailable)?;
        // SAFETY: fixed name, held owned parent, exclusive create without
        // following a symlink. No public writer or user-controlled data.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0o600 as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(classify(io::Error::last_os_error()));
        }
        // SAFETY: successful openat returned a new owned fd.
        let mut file = unsafe { File::from_raw_fd(fd) };
        self.remember(parent, name, &file, false)?;
        file.write_all(FIXTURE_PROJECT_TEXT.as_bytes())
            .map_err(classify)?;
        let final_meta = metadata(&file)?;
        if final_meta.len() != FIXTURE_PROJECT_TEXT.len() as u64 {
            return Err(Error::Changed);
        }
        let entry = self.created.last_mut().ok_or(Error::Changed)?;
        let final_stamp = Stamp::from(&final_meta);
        if !entry.child_id.same_identity(final_stamp) {
            return Err(Error::Changed);
        }
        entry.child_id = final_stamp;
        Ok(())
    }

    fn verify_anchor(&self) -> Result<(), Error> {
        if !self
            .anchor_id
            .same_identity(Stamp::from(&metadata(&self.anchor)?))
            || !self
                .anchor_id
                .same_identity(Stamp::from(&metadata(&temporary_anchor()?)?))
        {
            return Err(Error::Changed);
        }
        Ok(())
    }

    fn verify_entries(&self) -> Result<(), Error> {
        self.verify_anchor()?;
        for entry in &self.created {
            entry.verify()?;
        }
        Ok(())
    }

    fn cleanup(&mut self) -> Result<(), Error> {
        if self.cleanup_attempted {
            return Err(Error::Unavailable);
        }
        self.cleanup_attempted = true;
        // The private 0700 hierarchy excludes other UIDs. This is not an
        // adversarial same-UID atomic conditional-unlink guarantee. Recheck
        // all remaining owned ancestor/name relations before each exact
        // removal; a changed identity or unknown child stops cleanup.
        while !self.created.is_empty() {
            self.verify_entries()?;
            self.created.pop().ok_or(Error::Changed)?.remove()?;
        }
        Ok(())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.cleanup_attempted {
            let _ = self.cleanup();
        }
    }
}

/// Move-only private fixture root, held grant and one local read attempt.
/// The caller must obtain the current scope from the same real native actor
/// and independently commit/verify its tool admission. This object alone
/// does not authorize execution or disclosure. No path/FD accessors.
pub struct OwnedProjectReadFixture {
    grant: Option<ProjectGrant>,
    scratch: Scratch,
    grant_id: u64,
    acquired: CurrentWorkspace,
    attempted: bool,
    completed_revision: Option<u64>,
}

impl OwnedProjectReadFixture {
    /// Actual protected fixture: private local /tmp filesystem only. No
    /// production current_user mount/home policy is relaxed or asserted.
    pub fn new(acquired: CurrentWorkspace) -> Result<Self, Error> {
        let grant_id = ProtectedRootPolicy::session_seed()?;
        if acquired.revision == 0 {
            return Err(Error::InvalidScope);
        }
        crate::Binding::new(grant_id, acquired)?;
        let (mut scratch, root) = Scratch::new()?;
        let home = scratch.mkdir(&root, "home")?;
        let user = scratch.mkdir(&home, "user")?;
        let local = scratch.mkdir(&user, ".local")?;
        let share = scratch.mkdir(&local, "share")?;
        let _app = scratch.mkdir(&share, "com.ojbkxc.pixh")?;
        let projects = scratch.mkdir(&user, "projects")?;
        let work = scratch.mkdir(&projects, "work")?;
        let docs = scratch.mkdir(&work, "docs")?;
        scratch.write_fixture(&docs)?;

        let home_path = scratch.path.join("home/user");
        let app_path = home_path.join(".local/share/com.ojbkxc.pixh");
        let project_path = home_path.join("projects/work");
        let policy = Arc::new(ProtectedRootPolicy::from_paths(
            root,
            scratch.path.clone(),
            home_path,
            app_path,
            scratch.uid,
        )?);
        let grant = ProjectGrant::from_protected_native_candidate(
            grant_id,
            acquired,
            &project_path,
            policy,
        )?;
        grant.revalidate_native_candidate()?;
        Ok(Self {
            grant: Some(grant),
            scratch,
            grant_id,
            acquired,
            attempted: false,
            completed_revision: None,
        })
    }

    fn access(&self, current: CurrentWorkspace) -> AccessRequest {
        AccessRequest {
            grant_id: self.grant_id,
            workspace_id: self.acquired.workspace_id,
            workspace_epoch: self.acquired.workspace_epoch,
            expected_revision: current.revision,
        }
    }

    /// Actual held protected descriptor metadata only; current actor
    /// identity must be supplied and independently verified by native caller.
    pub fn observe(&self, current: CurrentWorkspace) -> Result<LiveGrantObservation<'_>, Error> {
        self.grant
            .as_ref()
            .ok_or(Error::Unavailable)?
            .observe_live_protected_scope(current, self.access(current))
    }

    /// One attempt even on stale/mismatched facts. No arbitrary component,
    /// length or operation. The exact parsed tool/arguments and real durable
    /// actor permit must have been independently matched by the native owner.
    pub fn read_once(
        &mut self,
        current: CurrentWorkspace,
        grant_id: u64,
        acquired_revision: u64,
        scope_sha256: [u8; 32],
    ) -> Result<TextFile, Error> {
        if self.attempted {
            return Err(Error::Unavailable);
        }
        self.attempted = true;
        let observed = self.observe(current)?;
        if observed.grant_id() != grant_id
            || observed.acquired_revision() != acquired_revision
            || observed.scope_sha256() != scope_sha256
            || observed.current_scope() != current
        {
            return Err(Error::ScopeMismatch);
        }
        self.scratch.verify_entries()?;
        let fixture_file = self.scratch.created.last().ok_or(Error::Changed)?;
        if fixture_file.directory {
            return Err(Error::Changed);
        }
        let expected = fixture_file.child_id;
        let grant = self.grant.as_ref().ok_or(Error::Unavailable)?;
        // Same fixed kernel reader, plus exact original file stamp at its
        // actual held O_PATH target before any data-descriptor opening.
        let result = grant.root.read_text_bounded_with_identity(
            &["docs".into(), "fixture.txt".into()],
            FIXTURE_MAX_BYTES,
            Some(expected),
        )?;
        // The exact actual kernel bytes, not substituted constant text.
        if result.bytes != FIXTURE_PROJECT_TEXT.len() || result.text != FIXTURE_PROJECT_TEXT {
            return Err(Error::Changed);
        }
        grant.revalidate_native_candidate()?;
        self.scratch.verify_entries()?;
        let after = self.observe(current)?;
        if after.scope_sha256() != scope_sha256
            || after.acquired_revision() != acquired_revision
            || after.grant_id() != grant_id
            || after.current_scope() != current
        {
            return Err(Error::Changed);
        }
        self.completed_revision = Some(current.revision);
        Ok(result)
    }

    /// Reobserve the original successfully read fixture at an independently
    /// supplied current actor scope. This verifies metadata only: no second
    /// data open, no bytes returned, no permission or disclosure token.
    pub fn verify_completed_read(
        &self,
        current: CurrentWorkspace,
        grant_id: u64,
        acquired_revision: u64,
        scope_sha256: [u8; 32],
    ) -> Result<(), Error> {
        let completed = self.completed_revision.ok_or(Error::Unavailable)?;
        if current.revision < completed {
            return Err(Error::ScopeMismatch);
        }
        let matches = |observed: &LiveGrantObservation<'_>| {
            observed.grant_id() == grant_id
                && observed.acquired_revision() == acquired_revision
                && observed.scope_sha256() == scope_sha256
                && observed.current_scope() == current
        };
        if !matches(&self.observe(current)?) {
            return Err(Error::ScopeMismatch);
        }
        self.scratch.verify_entries()?;
        let file = self.scratch.created.last().ok_or(Error::Changed)?;
        if file.directory {
            return Err(Error::Changed);
        }
        // Check the original full post-create stamp, not just inode identity.
        // The latter would miss modifications in place after the first read.
        // Both descriptors here are metadata-only checks of already owned
        // file identity and its current exact name under the held parent.
        let held = Stamp::from(&metadata(&file.child)?);
        let candidate = open_relative(&file.parent, &file.name, PATH_FLAGS, CHILD_RESOLVE)?;
        if held != file.child_id
            || Stamp::from(&metadata(&candidate)?) != file.child_id
            || Stamp::from(&metadata(&file.child)?) != file.child_id
        {
            return Err(Error::Changed);
        }
        self.scratch.verify_entries()?;
        if !matches(&self.observe(current)?) {
            return Err(Error::Changed);
        }
        Ok(())
    }

    /// Explicit actual cleanup proof, no recursive deletion and no retry
    /// after unknown/replaced/nonempty entries. Release the grant first.
    pub fn finish(mut self) -> Result<(), Error> {
        drop(self.grant.take());
        self.scratch.cleanup()
    }
}

/// Explicitly separate synthetic C5 product-actor fixture. Its constructor
/// always creates the same disposable, protected owned scratch hierarchy;
/// no caller path, real profile or production root policy. Unlike the
/// Stage A/B fixed one-read fixture, the *product actor's own* consumed
/// permit now governs the local operation. No change to that old API.
#[cfg(feature = "private-linux-project-product-fixture")]
pub struct OwnedProductGrantFixture(OwnedProjectReadFixture);

#[cfg(feature = "private-linux-project-product-fixture")]
impl OwnedProductGrantFixture {
    pub fn new(acquired: CurrentWorkspace) -> Result<Self, Error> {
        OwnedProjectReadFixture::new(acquired).map(Self)
    }

    /// Actual protected synthetic root retained for lifetime of borrow.
    /// Only trusted test code uses it with the real typed actor permit.
    pub fn grant_and_access(
        &self,
        current: CurrentWorkspace,
    ) -> Result<(&ProjectGrant, AccessRequest), Error> {
        let grant = self.0.grant.as_ref().ok_or(Error::Unavailable)?;
        let access = self.0.access(current);
        grant.revalidate_native_candidate()?;
        grant.observe_live_protected_scope(current, access)?;
        Ok((grant, access))
    }

    pub fn observe(&self, current: CurrentWorkspace) -> Result<LiveGrantObservation<'_>, Error> {
        self.0.observe(current)
    }

    pub fn finish(self) -> Result<(), Error> {
        self.0.finish()
    }
}

/// Fixed disposable C5 worker fixture owning the actual protected grant
/// and its scratch. No arbitrary caller path, no production policy bypass.
/// Outstanding operation prevents fixture cleanup: do not remove live or
/// unknown roots just to report success.
#[cfg(feature = "private-linux-project-product-fixture")]
pub struct OwnedProductCustodyFixture {
    owner: Option<crate::ProjectGrantCustody>,
    fixture: Option<OwnedProjectReadFixture>,
}
#[cfg(feature = "private-linux-project-product-fixture")]
impl OwnedProductCustodyFixture {
    pub fn new(acquired: CurrentWorkspace) -> Result<Self, Error> {
        let mut fixture = OwnedProjectReadFixture::new(acquired)?;
        let grant = fixture.grant.take().ok_or(Error::Unavailable)?;
        let owner = crate::ProjectGrantCustody::from_approved_native_grant(
            grant,
            acquired,
            fixture.access(acquired),
        )?;
        Ok(Self {
            owner: Some(owner),
            fixture: Some(fixture),
        })
    }
    pub fn begin_operation(&self) -> Result<crate::ProjectGrantUse, Error> {
        self.owner
            .as_ref()
            .ok_or(Error::Unavailable)?
            .begin_operation()
    }
    pub fn revoke(&self) {
        if let Some(owner) = &self.owner {
            owner.revoke();
        }
    }
    pub fn finish(mut self) -> Result<(), Error> {
        if self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.operation_active())
        {
            return Err(Error::Unavailable);
        }
        drop(self.owner.take());
        self.fixture.take().ok_or(Error::Unavailable)?.finish()
    }
}
#[cfg(feature = "private-linux-project-product-fixture")]
impl Drop for OwnedProductCustodyFixture {
    fn drop(&mut self) {
        if self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.operation_active())
        {
            self.revoke();
            if let Some(fixture) = &mut self.fixture {
                fixture.scratch.cleanup_attempted = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn scope() -> CurrentWorkspace {
        CurrentWorkspace {
            workspace_id: 4,
            workspace_epoch: 7,
            revision: 12,
        }
    }

    fn facts(fixture: &OwnedProjectReadFixture, current: CurrentWorkspace) -> (u64, u64, [u8; 32]) {
        let observed = fixture.observe(current).unwrap();
        (
            observed.grant_id(),
            observed.acquired_revision(),
            observed.scope_sha256(),
        )
    }

    fn open_attempts() -> usize {
        DATA_OPEN_ATTEMPTS.with(std::cell::Cell::get)
    }

    #[test]
    fn actual_owned_protected_fixture_reads_kernel_bytes_once_and_cleans_exact_root() {
        let mut fixture = OwnedProjectReadFixture::new(scope()).unwrap();
        let scratch = fixture.scratch.path.clone();
        let current = CurrentWorkspace {
            revision: 14,
            ..scope()
        };
        let fact = facts(&fixture, current);
        assert_eq!(facts(&fixture, scope()), fact);
        assert_ne!(fact.0, 0);
        assert_eq!(fact.1, 12);
        assert_ne!(fact.2, [0; 32]);
        let before = open_attempts();
        let result = fixture.read_once(current, fact.0, fact.1, fact.2).unwrap();
        assert_eq!(
            result,
            TextFile {
                bytes: FIXTURE_PROJECT_TEXT.len(),
                text: FIXTURE_PROJECT_TEXT.into(),
            }
        );
        assert_eq!(open_attempts(), before + 1);
        for revision in [14, 15, 16] {
            fixture
                .verify_completed_read(
                    CurrentWorkspace {
                        revision,
                        ..scope()
                    },
                    fact.0,
                    fact.1,
                    fact.2,
                )
                .unwrap();
            assert_eq!(open_attempts(), before + 1);
        }
        assert_eq!(
            fixture.read_once(current, fact.0, fact.1, fact.2),
            Err(Error::Unavailable)
        );
        assert_eq!(open_attempts(), before + 1);
        fixture.finish().unwrap();
        assert!(!scratch.exists());
    }

    #[test]
    fn wrong_live_fact_and_stale_scope_consume_attempt_before_any_data_open() {
        for disposition in 0..4 {
            let mut fixture = OwnedProjectReadFixture::new(scope()).unwrap();
            let scratch = fixture.scratch.path.clone();
            let current = CurrentWorkspace {
                revision: 14,
                ..scope()
            };
            let (id, acquired, digest) = facts(&fixture, current);
            let before = open_attempts();
            let refused = match disposition {
                0 => fixture.read_once(current, id ^ 1, acquired, digest),
                1 => fixture.read_once(current, id, acquired + 1, digest),
                2 => fixture.read_once(current, id, acquired, [0; 32]),
                3 => fixture.read_once(
                    CurrentWorkspace {
                        revision: 11,
                        ..scope()
                    },
                    id,
                    acquired,
                    digest,
                ),
                _ => unreachable!(),
            };
            assert!(matches!(
                refused,
                Err(Error::ScopeMismatch | Error::InvalidScope)
            ));
            assert_eq!(open_attempts(), before);
            assert_eq!(
                fixture.read_once(current, id, acquired, digest),
                Err(Error::Unavailable)
            );
            assert_eq!(open_attempts(), before);
            assert_eq!(
                fixture.verify_completed_read(current, id, acquired, digest),
                Err(Error::Unavailable)
            );
            assert_eq!(open_attempts(), before);
            fixture.finish().unwrap();
            assert!(!scratch.exists());
        }
    }

    #[test]
    fn completed_read_recheck_refuses_stale_facts_and_modified_file_without_reread() {
        let mut fixture = OwnedProjectReadFixture::new(scope()).unwrap();
        let scratch = fixture.scratch.path.clone();
        let file = scratch.join("home/user/projects/work/docs/fixture.txt");
        let current = CurrentWorkspace {
            revision: 14,
            ..scope()
        };
        let later = CurrentWorkspace {
            revision: 16,
            ..scope()
        };
        let (id, acquired, digest) = facts(&fixture, current);
        let before = open_attempts();
        assert_eq!(
            fixture.verify_completed_read(current, id, acquired, digest),
            Err(Error::Unavailable)
        );
        fixture.read_once(current, id, acquired, digest).unwrap();
        assert_eq!(open_attempts(), before + 1);
        for (wrong_scope, wrong_id, wrong_revision, wrong_digest) in [
            (scope(), id, acquired, digest),
            (later, id ^ 1, acquired, digest),
            (later, id, acquired + 1, digest),
            (later, id, acquired, [0; 32]),
            (
                CurrentWorkspace {
                    workspace_epoch: 8,
                    ..later
                },
                id,
                acquired,
                digest,
            ),
        ] {
            assert!(matches!(
                fixture.verify_completed_read(wrong_scope, wrong_id, wrong_revision, wrong_digest),
                Err(Error::ScopeMismatch | Error::InvalidScope)
            ));
        }
        fixture
            .verify_completed_read(later, id, acquired, digest)
            .unwrap();
        // Change in place: same inode, mode and length, different bytes.
        fs::write(&file, vec![b'x'; FIXTURE_PROJECT_TEXT.len()]).unwrap();
        assert_eq!(
            fixture.verify_completed_read(later, id, acquired, digest),
            Err(Error::Changed)
        );
        assert_eq!(
            fixture.read_once(later, id, acquired, digest),
            Err(Error::Unavailable)
        );
        assert_eq!(open_attempts(), before + 1);
        fixture.finish().unwrap();
        assert!(!scratch.exists());
    }

    #[test]
    fn completed_read_recheck_refuses_moved_root_and_same_text_new_inode() {
        for moved_root in [true, false] {
            let mut fixture = OwnedProjectReadFixture::new(scope()).unwrap();
            let scratch = fixture.scratch.path.clone();
            let work = scratch.join("home/user/projects/work");
            let file = work.join("docs/fixture.txt");
            let current = CurrentWorkspace {
                revision: 14,
                ..scope()
            };
            let later = CurrentWorkspace {
                revision: 16,
                ..scope()
            };
            let (id, acquired, digest) = facts(&fixture, current);
            let before = open_attempts();
            fixture.read_once(current, id, acquired, digest).unwrap();
            let saved = if moved_root {
                let saved = work.with_file_name("moved");
                fs::rename(&work, &saved).unwrap();
                fs::create_dir(&work).unwrap();
                fs::create_dir(work.join("docs")).unwrap();
                fs::write(&file, FIXTURE_PROJECT_TEXT).unwrap();
                saved
            } else {
                let saved = file.with_file_name("fixture.saved");
                fs::rename(&file, &saved).unwrap();
                fs::write(&file, FIXTURE_PROJECT_TEXT).unwrap();
                saved
            };
            assert!(
                fixture
                    .verify_completed_read(later, id, acquired, digest)
                    .is_err()
            );
            assert_eq!(open_attempts(), before + 1);
            fs::remove_file(&file).unwrap();
            if moved_root {
                fs::remove_dir(work.join("docs")).unwrap();
                fs::remove_dir(&work).unwrap();
                fs::rename(saved, &work).unwrap();
            } else {
                fs::rename(saved, &file).unwrap();
            }
            fixture.finish().unwrap();
            assert!(!scratch.exists());
        }
    }

    #[test]
    fn replaced_root_overbound_symlink_hardlink_and_same_text_replacement_refuse_before_data_open()
    {
        for disposition in 0..5 {
            let mut fixture = OwnedProjectReadFixture::new(scope()).unwrap();
            let scratch = fixture.scratch.path.clone();
            let work = scratch.join("home/user/projects/work");
            let docs = work.join("docs");
            let file = docs.join("fixture.txt");
            let moved = work.with_file_name("moved");
            let saved = file.with_file_name("fixture.saved");
            let link = file.with_file_name("fixture.link");
            let current = CurrentWorkspace {
                revision: 14,
                ..scope()
            };
            let (id, acquired, digest) = facts(&fixture, current);
            match disposition {
                0 => {
                    fs::rename(&work, &moved).unwrap();
                    fs::create_dir(&work).unwrap();
                    fs::create_dir(&docs).unwrap();
                    fs::write(&file, FIXTURE_PROJECT_TEXT).unwrap();
                }
                1 => fs::write(&file, vec![b'x'; FIXTURE_MAX_BYTES + 1]).unwrap(),
                2 => {
                    fs::rename(&file, &saved).unwrap();
                    symlink("fixture.saved", &file).unwrap();
                }
                3 => fs::hard_link(&file, &link).unwrap(),
                4 => {
                    fs::rename(&file, &saved).unwrap();
                    fs::write(&file, FIXTURE_PROJECT_TEXT).unwrap();
                }
                _ => unreachable!(),
            }
            let before = open_attempts();
            if disposition == 4 {
                // Exercise the actual kernel data-open boundary even if
                // replacement occurs AFTER a caller's precheck.
                let expected = fixture.scratch.created.last().unwrap().child_id;
                assert_eq!(
                    fixture
                        .grant
                        .as_ref()
                        .unwrap()
                        .root
                        .read_text_bounded_with_identity(
                            &["docs".into(), "fixture.txt".into()],
                            FIXTURE_MAX_BYTES,
                            Some(expected),
                        ),
                    Err(Error::Changed)
                );
                assert_eq!(open_attempts(), before);
            }
            assert!(matches!(
                fixture.read_once(current, id, acquired, digest),
                Err(Error::Changed | Error::TooLarge | Error::UnsafePath)
            ));
            assert_eq!(open_attempts(), before);
            assert_eq!(
                fixture.read_once(current, id, acquired, digest),
                Err(Error::Unavailable)
            );
            assert_eq!(open_attempts(), before);
            // Restore only test-created synthetic perturbations; no broad
            // cleanup or production path is involved.
            match disposition {
                0 => {
                    fs::remove_file(&file).unwrap();
                    fs::remove_dir(&docs).unwrap();
                    fs::remove_dir(&work).unwrap();
                    fs::rename(&moved, &work).unwrap();
                }
                1 => fs::write(&file, FIXTURE_PROJECT_TEXT).unwrap(),
                2 => {
                    fs::remove_file(&file).unwrap();
                    fs::rename(&saved, &file).unwrap();
                }
                3 => fs::remove_file(&link).unwrap(),
                4 => {
                    fs::remove_file(&file).unwrap();
                    fs::rename(&saved, &file).unwrap();
                }
                _ => unreachable!(),
            }
            fixture.finish().unwrap();
            assert!(!scratch.exists());
        }
    }

    #[test]
    fn cleanup_never_recursively_removes_unknown_child() {
        let fixture = OwnedProjectReadFixture::new(scope()).unwrap();
        let scratch = fixture.scratch.path.clone();
        let home = scratch.join("home/user");
        let project = home.join("projects/work/docs");
        let unknown = project.join("unexpected.txt");
        fs::write(&unknown, "owned test sentinel").unwrap();
        assert!(fixture.finish().is_err());
        assert_eq!(fs::read_to_string(&unknown).unwrap(), "owned test sentinel");
        // Explicitly remove only test-created sentinel and known empty
        // hierarchy after verifying the fixture did not delete it.
        fs::remove_file(&unknown).unwrap();
        for path in [
            project,
            home.join("projects/work"),
            home.join("projects"),
            home.join(".local/share/com.ojbkxc.pixh"),
            home.join(".local/share"),
            home.join(".local"),
            home,
            scratch.join("home"),
            scratch.clone(),
        ] {
            fs::remove_dir(path).unwrap();
        }
        assert!(!scratch.exists());
    }
}
