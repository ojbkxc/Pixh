//! Sole native custody of one actually acquired protected Linux grant.
//! The owner is not Clone and one move-only operation lease can be live.
//! Revocation is independent of a borrowed descriptor or pending dialog.
//! This is custody only: a borrow is not actor admission, native approval,
//! provider dispatch or proof that a concurrent operation had no effect.
use super::{AccessRequest, CurrentWorkspace, Error, LiveGrantObservation, ProjectGrant};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Inner {
    grant: ProjectGrant,
    acquired: CurrentWorkspace,
    grant_id: u64,
    scope_sha256: [u8; 32],
    revoked: AtomicBool,
    leased: AtomicBool,
    // Only the active operation's cancellation signal. No effect permit.
    revoke_cancel: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

pub struct ProjectGrantCustody {
    inner: Arc<Inner>,
}

/// One unique operation owner, movable between worker and native dialog
/// phases. No duplicate grant, root acquisition, Clone or serialization.
/// Dropping a lease does not remove a durable actor admission or undo IO.
pub struct ProjectGrantUse {
    inner: Arc<Inner>,
    cancel_registered: AtomicBool,
}

impl ProjectGrantCustody {
    /// Trusted native owner only, after actual affirmative folder consent.
    /// Verify the protected selection and exact acquisition scope before
    /// moving the sole real grant into native custody.
    pub fn from_approved_native_grant(
        grant: ProjectGrant,
        selected: CurrentWorkspace,
        access: AccessRequest,
    ) -> Result<Self, Error> {
        grant.revalidate_native_candidate()?;
        let observed = grant.observe_live_protected_scope(selected, access)?;
        if observed.current_scope() != selected
            || observed.acquired_revision() != selected.revision
            || observed.grant_id() != access.grant_id
        {
            return Err(Error::ScopeMismatch);
        }
        let grant_id = observed.grant_id();
        let scope_sha256 = observed.scope_sha256();
        Ok(Self {
            inner: Arc::new(Inner {
                grant,
                acquired: selected,
                grant_id,
                scope_sha256,
                revoked: AtomicBool::new(false),
                leased: AtomicBool::new(false),
                revoke_cancel: Mutex::new(None),
            }),
        })
    }

    /// No queued wait. A second operation against the same grant refuses
    /// until the previous move-only lease has actually been released.
    pub fn begin_operation(&self) -> Result<ProjectGrantUse, Error> {
        if self.is_revoked() {
            return Err(Error::Unavailable);
        }
        self.inner
            .leased
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Unavailable)?;
        if self.is_revoked() {
            self.inner.leased.store(false, Ordering::Release);
            return Err(Error::Unavailable);
        }
        Ok(ProjectGrantUse {
            inner: self.inner.clone(),
            cancel_registered: AtomicBool::new(false),
        })
    }

    /// Can be called independently of the operation, even while a worker
    /// holds an actual borrow. No wait/lock or re-acquisition after revoke.
    pub fn revoke(&self) {
        self.inner.revoked.store(true, Ordering::Release);
        // The callback is the current operation's cancellation-only latch.
        // Never call under the mutex; no owner/worker lock ordering cycle.
        let cancel = self
            .inner
            .revoke_cancel
            .lock()
            .ok()
            .and_then(|mut hook| hook.take());
        if let Some(cancel) = cancel {
            cancel();
        }
    }

    pub fn is_revoked(&self) -> bool {
        self.inner.revoked.load(Ordering::Acquire)
    }

    pub fn operation_active(&self) -> bool {
        self.inner.leased.load(Ordering::Acquire)
    }
}

impl Drop for ProjectGrantCustody {
    fn drop(&mut self) {
        self.revoke();
    }
}

impl ProjectGrantUse {
    /// Register the original operation cancellation hook once, before any
    /// consent or effect. A previously revoked owner invokes it immediately;
    /// the independent atomic flag remains authoritative and can be polled.
    pub fn register_revocation_cancel(
        &self,
        cancel: impl FnOnce() + Send + 'static,
    ) -> Result<(), Error> {
        self.cancel_registered
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Unavailable)?;
        let mut hook = self
            .inner
            .revoke_cancel
            .lock()
            .map_err(|_| Error::Unavailable)?;
        if hook.is_some() {
            return Err(Error::Unavailable);
        }
        if self.is_revoked() {
            drop(hook);
            cancel();
            return Err(Error::Unavailable);
        }
        *hook = Some(Box::new(cancel));
        Ok(())
    }
    pub fn is_revoked(&self) -> bool {
        self.inner.revoked.load(Ordering::Acquire)
    }

    pub fn require_live(&self) -> Result<(), Error> {
        if self.is_revoked() {
            return Err(Error::Unavailable);
        }
        self.inner.grant.revalidate_native_candidate()?;
        if self.is_revoked() {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    /// Trusted native/worker phases only. Obtain selected from the same
    /// current actor. Verify actual protected descriptor and captured
    /// acquisition identity again; no renderer path or caller grant ID.
    /// Caller must independently check revocation/cancellation immediately
    /// before and after any admitted operation; already started effects
    /// cannot be undone by an atomic flag.
    pub fn grant_and_access(
        &self,
        selected: CurrentWorkspace,
    ) -> Result<(&ProjectGrant, AccessRequest), Error> {
        self.require_live()?;
        let acquired = self.inner.acquired;
        if selected.workspace_id != acquired.workspace_id
            || selected.workspace_epoch != acquired.workspace_epoch
            || selected.revision < acquired.revision
        {
            return Err(Error::ScopeMismatch);
        }
        let access = AccessRequest {
            grant_id: self.inner.grant_id,
            workspace_id: acquired.workspace_id,
            workspace_epoch: acquired.workspace_epoch,
            expected_revision: selected.revision,
        };
        let observed = self
            .inner
            .grant
            .observe_live_protected_scope(selected, access)?;
        if observed.acquired_revision() != acquired.revision
            || observed.grant_id() != self.inner.grant_id
            || observed.scope_sha256() != self.inner.scope_sha256
            || observed.current_scope() != selected
        {
            return Err(Error::Changed);
        }
        self.require_live()?;
        Ok((&self.inner.grant, access))
    }

    pub fn observe(&self, selected: CurrentWorkspace) -> Result<LiveGrantObservation<'_>, Error> {
        let (grant, access) = self.grant_and_access(selected)?;
        let observed = grant.observe_live_protected_scope(selected, access)?;
        self.require_live()?;
        Ok(observed)
    }
}

impl Drop for ProjectGrantUse {
    fn drop(&mut self) {
        // Clear the old operation hook before another lease may begin.
        if let Ok(mut hook) = self.inner.revoke_cancel.lock() {
            drop(hook.take());
        }
        self.inner.leased.store(false, Ordering::Release);
    }
}
