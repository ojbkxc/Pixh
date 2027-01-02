//! Original native-only model admission metadata and settlement records.
//! No network, provider credentials, execution handles, renderer authority,
//! retry scheduler or second run-phase state machine lives here.
use super::*;
use pixh_core::{DispatchFence, RunView};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSelection {
    /// Opaque native-owned identity; no endpoint or key.
    pub profile_id: u64,
    pub profile_revision: u64,
    pub model: String,
    /// Exact committed transcript context digest, not HTTP payload digest.
    pub context_sha256: [u8; 32],
}
impl ModelSelection {
    pub(super) fn validate(&self) -> Result<(), StoreError> {
        if self.profile_id == 0
            || self.profile_revision == 0
            || self.profile_revision > MAX_REV
            || self.model.is_empty()
            || self.model.len() > 256
            || !self
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':'))
        {
            return Err(StoreError::InvalidInput);
        }
        Ok(())
    }
    pub(super) fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"PIXH-model-selection-v1\0");
        for n in [
            self.profile_id,
            self.profile_revision,
            self.model.len() as u64,
        ] {
            hash.update(n.to_le_bytes());
        }
        hash.update(self.model.as_bytes());
        hash.update(self.context_sha256);
        hash.finalize().into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelBinding {
    pub key: RunKey,
    pub user_message: RequestId,
    pub authorized_revision: u64,
    pub selection: ModelSelection,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelReadback {
    pub revision: u64,
    pub binding: ModelBinding,
    /// The existing core's authoritative state; not a parallel lifecycle.
    pub run: RunView,
    /// Non-success fact independent of local core phase. None is not success;
    /// success requires an actual core result ID. Remote unknown is never
    /// a claim that the provider stopped, did not bill, or refunded.
    pub termination: Option<ModelEndReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelEndReason {
    /// Trusted owner positively established that this exact request was not attempted.
    NotAttempted,
    /// Exact local transport ended; external provider effect remains unknown.
    RemoteOutcomeUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelContext {
    pub scope: TranscriptScope,
    pub user_message: RequestId,
    pub revision: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Admission {
    pub(super) binding: ModelBinding,
    workspace_revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Completion {
    pub(super) key: RunKey,
    pub(super) fence: DispatchFence,
    pub(super) selection_sha256: [u8; 32],
    pub(super) write: transcript::TranscriptWrite,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct End {
    pub(super) key: RunKey,
    pub(super) fence: DispatchFence,
    pub(super) user_message: RequestId,
    pub(super) selection_sha256: [u8; 32],
    pub(super) reason: ModelEndReason,
}
impl End {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(8);
        put_key(out, self.key);
        out.extend_from_slice(&self.fence.get().to_le_bytes());
        out.extend_from_slice(&self.user_message.get().to_le_bytes());
        out.extend_from_slice(&self.selection_sha256);
        out.push(match self.reason {
            ModelEndReason::NotAttempted => 1,
            ModelEndReason::RemoteOutcomeUnknown => 2,
        });
    }
    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.len() != 74 {
            return Err(StoreError::CorruptState);
        }
        Ok(Self {
            key: key_at(raw, 1)?,
            fence: DispatchFence::from_persisted(u64_at(raw, 25)?)
                .ok_or(StoreError::CorruptState)?,
            user_message: RequestId::new(u64_at(raw, 33)?).ok_or(StoreError::CorruptState)?,
            selection_sha256: raw[41..73]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            reason: match raw[73] {
                1 => ModelEndReason::NotAttempted,
                2 => ModelEndReason::RemoteOutcomeUnknown,
                _ => return Err(StoreError::CorruptState),
            },
        })
    }
}

fn key_at(raw: &[u8], offset: usize) -> Result<RunKey, StoreError> {
    Ok(RunKey {
        workspace: WorkspaceId::new(u64_at(raw, offset)?).ok_or(StoreError::CorruptState)?,
        epoch: WorkspaceEpoch::new(u64_at(raw, offset + 8)?).ok_or(StoreError::CorruptState)?,
        run: RunId::new(u64_at(raw, offset + 16)?).ok_or(StoreError::CorruptState)?,
    })
}
fn put_key(out: &mut Vec<u8>, key: RunKey) {
    for n in [key.workspace.get(), key.epoch.get(), key.run.get()] {
        out.extend_from_slice(&n.to_le_bytes());
    }
}
impl Admission {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(6);
        put_key(out, self.binding.key);
        for value in [
            self.binding.user_message.get(),
            self.binding.authorized_revision,
            self.workspace_revision,
            self.binding.selection.profile_id,
            self.binding.selection.profile_revision,
        ] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&self.binding.selection.context_sha256);
        out.extend_from_slice(self.binding.selection.model.as_bytes());
    }
    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if !(98..=353).contains(&raw.len()) {
            return Err(StoreError::CorruptState);
        }
        let selection = ModelSelection {
            profile_id: u64_at(raw, 49)?,
            profile_revision: u64_at(raw, 57)?,
            context_sha256: raw[65..97]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            model: std::str::from_utf8(&raw[97..])
                .map_err(|_| StoreError::CorruptState)?
                .to_owned(),
        };
        selection.validate().map_err(|_| StoreError::CorruptState)?;
        Ok(Self {
            binding: ModelBinding {
                key: key_at(raw, 1)?,
                user_message: RequestId::new(u64_at(raw, 25)?).ok_or(StoreError::CorruptState)?,
                authorized_revision: u64_at(raw, 33)?,
                selection,
            },
            workspace_revision: u64_at(raw, 41)?,
        })
    }
}
impl Completion {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(7);
        put_key(out, self.key);
        out.extend_from_slice(&self.fence.get().to_le_bytes());
        out.extend_from_slice(&self.selection_sha256);
        self.write.encode(out);
    }
    pub(super) fn decode(
        raw: &[u8],
        conn: &Connection,
        request: RequestId,
    ) -> Result<Self, StoreError> {
        if raw.len() != 130 {
            return Err(StoreError::CorruptState);
        }
        Ok(Self {
            key: key_at(raw, 1)?,
            fence: DispatchFence::from_persisted(u64_at(raw, 25)?)
                .ok_or(StoreError::CorruptState)?,
            selection_sha256: raw[33..65]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            write: transcript::TranscriptWrite::decode_body(&raw[65..], conn, request)?,
        })
    }
}

fn scope_desk(state: &Catalog, scope: TranscriptScope) -> Result<&Desk, StoreError> {
    let d = state
        .desks
        .get(&scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if d.workspace.epoch() != scope.epoch {
        return Err(StoreError::Core(CoreError::ScopeMismatch));
    }
    Ok(d)
}
fn scope_of(key: RunKey) -> TranscriptScope {
    TranscriptScope {
        workspace: key.workspace,
        epoch: key.epoch,
    }
}
fn bound(state: &Catalog, key: RunKey) -> Result<(&Desk, &ModelBinding), StoreError> {
    let desk = scope_desk(state, scope_of(key))?;
    let binding = desk.models.get(&key.run).ok_or(StoreError::InvalidInput)?;
    if binding.key != key {
        return Err(StoreError::CorruptState);
    }
    Ok((desk, binding))
}
pub(super) fn readback(
    state: &Catalog,
    key: RunKey,
    expected: u64,
) -> Result<ModelReadback, StoreError> {
    #[cfg(feature = "provider-protocol-journal")]
    if super::protocol_model::is_protocol(state, key)? {
        return Err(StoreError::CapabilitiesDisabled);
    }
    readback_bound(state, key, expected)
}
pub(super) fn readback_bound(
    state: &Catalog,
    key: RunKey,
    expected: u64,
) -> Result<ModelReadback, StoreError> {
    let (d, b) = bound(state, key)?;
    if state.revision != expected {
        return Err(StoreError::RevisionConflict);
    }
    Ok(ModelReadback {
        revision: state.revision,
        binding: b.clone(),
        run: *d.workspace.get(key)?,
        termination: d.model_ends.get(&key.run).copied(),
    })
}

/// If admission acknowledgement disappeared, reconcile by original exact
/// user message, without guessing an auto run ID or creating another attempt.
pub(super) fn readback_for_user(
    state: &Catalog,
    scope: TranscriptScope,
    user: RequestId,
    expected: u64,
) -> Result<Option<ModelReadback>, StoreError> {
    let desk = scope_desk(state, scope)?;
    if state.revision != expected {
        return Err(StoreError::RevisionConflict);
    }
    // One exact canonical decimal ID per poll, rather than allocating it
    // for every retained user row. Latest-send status usually finds the
    // source at the tail; historical reconciliation still scans as needed.
    let user_id = user.get().to_string();
    if !desk
        .transcript
        .iter()
        .rev()
        .any(|entry| entry.role == "user" && entry.id == user_id)
    {
        return Err(StoreError::InvalidInput);
    }
    match desk
        .models
        .values()
        .find(|binding| binding.user_message == user)
    {
        Some(binding) => readback(state, binding.key, expected).map(Some),
        None => Ok(None),
    }
}

/// Canonical prefix of the exact current scoped transcript, ending at the
/// selected user message. No silently truncated context or foreign scope.
pub(super) fn context(
    state: &Catalog,
    scope: TranscriptScope,
    user: RequestId,
    expected: u64,
) -> Result<ModelContext, StoreError> {
    let desk = scope_desk(state, scope)?;
    if state.revision != expected {
        return Err(StoreError::RevisionConflict);
    }
    let tail = desk.transcript.last().ok_or(StoreError::InvalidInput)?;
    if tail.role != "user" || tail.id != user.get().to_string() {
        return Err(StoreError::InvalidInput);
    }
    let mut hash = Sha256::new();
    hash.update(b"PIXH-model-context-v1\0");
    for value in [
        scope.workspace.get(),
        scope.epoch.get(),
        user.get(),
        desk.transcript.len() as u64,
    ] {
        hash.update(value.to_le_bytes());
    }
    for entry in &desk.transcript {
        let role = match entry.role {
            "user" => 1,
            "assistant" => 2,
            _ => return Err(StoreError::CorruptState),
        };
        let reply = entry
            .reply_to
            .as_deref()
            .map(positive)
            .transpose()?
            .unwrap_or(0);
        hash.update([role]);
        for value in [
            positive(&entry.id)?,
            entry.revision,
            reply,
            entry.text.len() as u64,
        ] {
            hash.update(value.to_le_bytes());
        }
        hash.update(entry.text.as_bytes());
    }
    Ok(ModelContext {
        scope,
        user_message: user,
        revision: state.revision,
        sha256: hash.finalize().into(),
    })
}
pub(super) fn local_admission(
    state: &Catalog,
    scope: TranscriptScope,
    user: RequestId,
    selection: ModelSelection,
) -> Result<Record, StoreError> {
    let Record::Core {
        workspace_revision,
        command: Command::Queue(key),
    } = state.local_queue(scope.workspace, scope.epoch)?
    else {
        return Err(StoreError::CorruptState);
    };
    Ok(Record::ModelAdmit(Admission {
        binding: ModelBinding {
            key,
            user_message: user,
            authorized_revision: state.revision,
            selection,
        },
        workspace_revision,
    }))
}

pub(super) fn admit(state: &mut Catalog, admission: &Admission) -> Result<Intent, StoreError> {
    let binding = &admission.binding;
    binding.selection.validate()?;
    let key = binding.key;
    let ctx = context(
        state,
        scope_of(key),
        binding.user_message,
        binding.authorized_revision,
    )?;
    if ctx.sha256 != binding.selection.context_sha256 {
        return Err(StoreError::RequestConflict);
    }
    let desk = scope_desk(state, scope_of(key))?;
    if desk
        .models
        .values()
        .any(|old| old.user_message == binding.user_message)
    {
        return Err(StoreError::RequestConflict);
    }
    for old in desk.models.values() {
        if desk.workspace.get(old.key)?.phase != RunPhase::Closed {
            return Err(StoreError::Core(CoreError::AtCapacity));
        }
    }
    // Reuse the actual core queue and arm transitions in one global record.
    // Queue is not separately published, and no launch escapes until commit.
    if state.apply_core(admission.workspace_revision, Command::Queue(key))? != (true, None) {
        return Err(StoreError::CorruptState);
    }
    let rev = scope_desk(state, scope_of(key))?.workspace.revision();
    let (changed, intent) = state.apply_core(rev, Command::ArmDispatch(key))?;
    let Some(launch @ Intent::Launch { key: admitted, .. }) = intent else {
        return Err(StoreError::CorruptState);
    };
    if !changed || admitted != key {
        return Err(StoreError::CorruptState);
    }
    let desk = state
        .desks
        .get_mut(&key.workspace)
        .ok_or(StoreError::CorruptState)?;
    if desk.models.insert(key.run, binding.clone()).is_some() {
        return Err(StoreError::CorruptState);
    }
    Ok(launch)
}

pub(super) fn reject_generic_core(state: &Catalog, command: Command) -> Result<(), StoreError> {
    let key = command.key();
    #[cfg(feature = "provider-protocol-journal")]
    if super::protocol_model::is_protocol(state, key)? {
        return Err(StoreError::CapabilitiesDisabled);
    }
    let desk = scope_desk(state, scope_of(key))?;
    // Only the original core's cancellation latch is exposed for a model
    // admission. Trusted completion uses the atomic model record instead.
    if desk.models.contains_key(&key.run) && !matches!(command, Command::RequestCancel(_)) {
        return Err(StoreError::Core(CoreError::InvalidPhase));
    }
    Ok(())
}
pub(super) fn reject_generic_reply(
    state: &Catalog,
    write: &transcript::TranscriptWrite,
) -> Result<(), StoreError> {
    if let Some(reply) = write.reply_to {
        let desk = scope_desk(state, write.scope)?;
        if desk.models.values().any(|b| b.user_message == reply) {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
    }
    Ok(())
}
pub(super) fn complete(
    state: &mut Catalog,
    request: RequestId,
    completion: &Completion,
) -> Result<(), StoreError> {
    #[cfg(feature = "provider-protocol-journal")]
    if super::protocol_model::is_protocol(state, completion.key)? {
        return Err(StoreError::CapabilitiesDisabled);
    }
    complete_bound(state, request, completion)
}
pub(super) fn complete_bound(
    state: &mut Catalog,
    request: RequestId,
    completion: &Completion,
) -> Result<(), StoreError> {
    let key = completion.key;
    let (desk, binding) = bound(state, key)?;
    let run = desk.workspace.get(key)?;
    if run.fence != Some(completion.fence) {
        return Err(StoreError::Core(CoreError::WrongFence));
    }
    if run.phase != RunPhase::DispatchUncertain || run.cancel_requested {
        return Err(StoreError::Core(CoreError::InvalidPhase));
    }
    if completion.write.scope != scope_of(key)
        || completion.write.reply_to != Some(binding.user_message)
        || completion.write.body_bytes().is_none()
    {
        return Err(StoreError::InvalidInput);
    }
    if completion.selection_sha256 != binding.selection.digest() {
        return Err(StoreError::RequestConflict);
    }
    // The trusted caller asserts actual confirmed local terminal result.
    // ConfirmExit+RecordResult+one full assistant body share one commit.
    // This does not claim a network call was performed by the store.
    let rev = desk.workspace.revision();
    if state.apply_core(
        rev,
        Command::ConfirmExit {
            key,
            fence: completion.fence,
        },
    )? != (true, None)
    {
        return Err(StoreError::CorruptState);
    }
    let rev = scope_desk(state, scope_of(key))?.workspace.revision();
    let result = ResultId::new(request.get()).ok_or(StoreError::CorruptState)?;
    if state.apply_core(
        rev,
        Command::RecordResult {
            key,
            fence: completion.fence,
            result,
        },
    )? != (true, None)
    {
        return Err(StoreError::CorruptState);
    }
    transcript::append(state, request, &completion.write)
}

/// Trusted native owner only: exact one local terminal fact, no assistant
/// or result ID. The existing core alone controls phase/capacity.
pub(super) fn end(state: &mut Catalog, end: &End) -> Result<(), StoreError> {
    #[cfg(feature = "provider-protocol-journal")]
    if super::protocol_model::is_protocol(state, end.key)? {
        return Err(StoreError::CapabilitiesDisabled);
    }
    end_bound(state, end)
}
pub(super) fn end_bound(state: &mut Catalog, end: &End) -> Result<(), StoreError> {
    let (desk, binding) = bound(state, end.key)?;
    let run = desk.workspace.get(end.key)?;
    if run.fence != Some(end.fence) {
        return Err(StoreError::Core(CoreError::WrongFence));
    }
    if run.phase != RunPhase::DispatchUncertain || desk.model_ends.contains_key(&end.key.run) {
        return Err(StoreError::Core(CoreError::InvalidPhase));
    }
    if binding.user_message != end.user_message
        || binding.selection.digest() != end.selection_sha256
    {
        return Err(StoreError::RequestConflict);
    }
    let rev = desk.workspace.revision();
    let fact = match end.reason {
        ModelEndReason::NotAttempted => Command::ConfirmNoEffect {
            key: end.key,
            fence: end.fence,
        },
        ModelEndReason::RemoteOutcomeUnknown => Command::ConfirmExit {
            key: end.key,
            fence: end.fence,
        },
    };
    if state.apply_core(rev, fact)? != (true, None) {
        return Err(StoreError::CorruptState);
    }
    let desk = state
        .desks
        .get_mut(&end.key.workspace)
        .ok_or(StoreError::CorruptState)?;
    if desk.model_ends.insert(end.key.run, end.reason).is_some() {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

/// Only a model-bound run can be cancelled through this dedicated API.
/// No new stop intent until a real owned worker has been wired.
pub(super) fn cancel(state: &Catalog, key: RunKey) -> Result<Record, StoreError> {
    let (desk, _) = bound(state, key)?;
    if !matches!(
        desk.workspace.get(key)?.phase,
        RunPhase::DispatchUncertain | RunPhase::Closed
    ) {
        return Err(StoreError::Core(CoreError::InvalidPhase));
    }
    state.core_record(Command::RequestCancel(key))
}
