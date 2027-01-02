//! Explicit v8 Anthropic journal. The existing core still owns run phase,
//! fence, result identity and cancellation. No credential, endpoint text,
//! runtime transport or replayed network intent is stored here.
use super::*;
use pixh_core::DispatchFence;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub provider_catalog_revision: u64,
    pub max_tokens: u32,
    pub route_sha256: [u8; 32],
    pub request_sha256: [u8; 32],
    pub consent_sha256: [u8; 32],
}
impl Binding {
    pub fn protocol(&self) -> ProviderProtocol {
        ProviderProtocol::AnthropicMessages
    }
    pub fn credential_policy(&self) -> ProviderCredentialPolicy {
        ProviderCredentialPolicy::FreshAnthropicApiKey
    }
    fn validate(&self) -> Result<(), StoreError> {
        if self.provider_catalog_revision == 0
            || self.provider_catalog_revision > MAX_REV
            || !(1..=131_072).contains(&self.max_tokens)
        {
            return Err(StoreError::InvalidInput);
        }
        Ok(())
    }
    fn encode(&self, out: &mut Vec<u8>) {
        // Fixed, explicit Anthropic Messages and fresh Anthropic key policy.
        // These values MUST NOT ever denote an OpenAI request.
        out.extend_from_slice(&[1, 1]);
        out.extend_from_slice(&self.provider_catalog_revision.to_le_bytes());
        out.extend_from_slice(&self.max_tokens.to_le_bytes());
        out.extend_from_slice(&self.route_sha256);
        out.extend_from_slice(&self.request_sha256);
        out.extend_from_slice(&self.consent_sha256);
    }
    fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.len() != 110 || raw[..2] != [1, 1] {
            return Err(StoreError::CorruptState);
        }
        let result = Self {
            provider_catalog_revision: u64_at(raw, 2)?,
            max_tokens: u32::from_le_bytes(
                raw[10..14]
                    .try_into()
                    .map_err(|_| StoreError::CorruptState)?,
            ),
            route_sha256: raw[14..46]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            request_sha256: raw[46..78]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
            consent_sha256: raw[78..110]
                .try_into()
                .map_err(|_| StoreError::CorruptState)?,
        };
        result.validate().map_err(|_| StoreError::CorruptState)?;
        Ok(result)
    }
    pub(super) fn digest(&self, model: &ModelBinding) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"PIXH-protocol-model-binding-v1\0");
        for n in [
            model.key.workspace.get(),
            model.key.epoch.get(),
            model.key.run.get(),
            model.user_message.get(),
            model.authorized_revision,
        ] {
            h.update(n.to_le_bytes());
        }
        h.update(model.selection.digest());
        let mut extra = Vec::with_capacity(110);
        self.encode(&mut extra);
        h.update(extra);
        h.finalize().into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolModelReadback {
    pub model: ModelReadback,
    pub protocol: Binding,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Write {
    Admit {
        admission: model::Admission,
        protocol: Binding,
    },
    Complete {
        target_sha256: [u8; 32],
        completion: model::Completion,
    },
    Terminal {
        target_sha256: [u8; 32],
        end: model::End,
    },
    Cancel {
        target_sha256: [u8; 32],
        key: RunKey,
        fence: DispatchFence,
    },
}
impl Write {
    pub(super) fn body_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Complete { completion, .. } => completion.write.body_bytes(),
            _ => None,
        }
    }
    pub(super) fn is_admit(&self) -> bool {
        matches!(self, Self::Admit { .. })
    }
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Admit {
                admission,
                protocol,
            } => {
                out.push(37);
                protocol.encode(out);
                admission.encode(out);
            }
            Self::Complete {
                target_sha256,
                completion,
            } => {
                out.push(38);
                out.extend_from_slice(target_sha256);
                completion.encode(out);
            }
            Self::Terminal { target_sha256, end } => {
                out.push(39);
                out.extend_from_slice(target_sha256);
                end.encode(out);
            }
            Self::Cancel {
                target_sha256,
                key,
                fence,
            } => {
                out.push(40);
                out.extend_from_slice(target_sha256);
                for value in [
                    key.workspace.get(),
                    key.epoch.get(),
                    key.run.get(),
                    fence.get(),
                ] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
    pub(super) fn decode(
        raw: &[u8],
        conn: &Connection,
        request: RequestId,
    ) -> Result<Self, StoreError> {
        match raw.first() {
            Some(37) if raw.get(111) == Some(&6) => Ok(Self::Admit {
                protocol: Binding::decode(&raw[1..111])?,
                admission: model::Admission::decode(&raw[111..])?,
            }),
            Some(38) if raw.get(33) == Some(&7) => Ok(Self::Complete {
                target_sha256: raw[1..33]
                    .try_into()
                    .map_err(|_| StoreError::CorruptState)?,
                completion: model::Completion::decode(&raw[33..], conn, request)?,
            }),
            Some(39) if raw.get(33) == Some(&8) => {
                let end = model::End::decode(&raw[33..])?;
                Ok(Self::Terminal {
                    target_sha256: raw[1..33]
                        .try_into()
                        .map_err(|_| StoreError::CorruptState)?,
                    end,
                })
            }
            Some(40) if raw.len() == 65 => Ok(Self::Cancel {
                target_sha256: raw[1..33]
                    .try_into()
                    .map_err(|_| StoreError::CorruptState)?,
                key: RunKey {
                    workspace: WorkspaceId::new(u64_at(raw, 33)?)
                        .ok_or(StoreError::CorruptState)?,
                    epoch: WorkspaceEpoch::new(u64_at(raw, 41)?).ok_or(StoreError::CorruptState)?,
                    run: RunId::new(u64_at(raw, 49)?).ok_or(StoreError::CorruptState)?,
                },
                fence: DispatchFence::from_persisted(u64_at(raw, 57)?)
                    .ok_or(StoreError::CorruptState)?,
            }),
            _ => Err(StoreError::CorruptState),
        }
    }
}

pub(super) fn is_protocol(state: &Catalog, key: RunKey) -> Result<bool, StoreError> {
    let desk = state
        .desks
        .get(&key.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if desk.workspace.epoch() != key.epoch {
        return Err(StoreError::Core(CoreError::ScopeMismatch));
    }
    Ok(desk.protocol_models.contains_key(&key.run))
}
fn target(state: &Catalog, key: RunKey) -> Result<(&ModelBinding, &Binding), StoreError> {
    if !is_protocol(state, key)? {
        return Err(StoreError::CapabilitiesDisabled);
    }
    let desk = state
        .desks
        .get(&key.workspace)
        .ok_or(StoreError::CorruptState)?;
    let model = desk.models.get(&key.run).ok_or(StoreError::CorruptState)?;
    let protocol = desk
        .protocol_models
        .get(&key.run)
        .ok_or(StoreError::CorruptState)?;
    if model.key != key {
        return Err(StoreError::CorruptState);
    }
    Ok((model, protocol))
}
pub(super) fn readback(
    state: &Catalog,
    key: RunKey,
    expected: u64,
) -> Result<ProtocolModelReadback, StoreError> {
    if state.revision != expected {
        return Err(StoreError::RevisionConflict);
    }
    let (_, protocol) = target(state, key)?;
    Ok(ProtocolModelReadback {
        model: model::readback_bound(state, key, expected)?,
        protocol: protocol.clone(),
    })
}
/// Lost admission acknowledgement is reconciled by the original durable
/// user message. A legacy-bound user is not reported as an absent typed run.
pub(super) fn readback_for_user(
    state: &Catalog,
    scope: TranscriptScope,
    user: RequestId,
    expected: u64,
) -> Result<Option<ProtocolModelReadback>, StoreError> {
    if state.revision != expected {
        return Err(StoreError::RevisionConflict);
    }
    let desk = state
        .desks
        .get(&scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if desk.workspace.epoch() != scope.epoch {
        return Err(StoreError::Core(CoreError::ScopeMismatch));
    }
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

pub(super) fn admission(
    state: &Catalog,
    scope: TranscriptScope,
    user: RequestId,
    selection: ModelSelection,
    protocol: Binding,
) -> Result<Record, StoreError> {
    protocol.validate()?;
    let Record::ModelAdmit(admission) = model::local_admission(state, scope, user, selection)?
    else {
        return Err(StoreError::CorruptState);
    };
    Ok(Record::ProtocolModel(Write::Admit {
        admission,
        protocol,
    }))
}
pub(super) fn completion(
    state: &Catalog,
    key: RunKey,
    fence: DispatchFence,
    evidence: pixh_provider::registry::protocol::AnthropicCompletionEvidence,
) -> Result<Record, StoreError> {
    let (binding, protocol) = target(state, key)?;
    if evidence.profile_version().id().get() != binding.selection.profile_id
        || evidence.profile_version().revision() != binding.selection.profile_revision
        || evidence.protocol() != protocol.protocol()
        || evidence.model().as_str() != binding.selection.model
        || evidence.context_sha256() != binding.selection.context_sha256
        || evidence.request_sha256() != protocol.request_sha256
        || evidence.consent_sha256() != protocol.consent_sha256
    {
        return Err(StoreError::RequestConflict);
    }
    let completion = model::Completion {
        key,
        fence,
        selection_sha256: binding.selection.digest(),
        write: transcript::TranscriptWrite::new_body(
            TranscriptScope {
                workspace: key.workspace,
                epoch: key.epoch,
            },
            Some(binding.user_message),
            evidence.body(),
        )?,
    };
    Ok(Record::ProtocolModel(Write::Complete {
        target_sha256: protocol.digest(binding),
        completion,
    }))
}
pub(super) fn terminal(
    state: &Catalog,
    key: RunKey,
    fence: DispatchFence,
    reason: ModelEndReason,
) -> Result<Record, StoreError> {
    let (binding, protocol) = target(state, key)?;
    Ok(Record::ProtocolModel(Write::Terminal {
        target_sha256: protocol.digest(binding),
        end: model::End {
            key,
            fence,
            user_message: binding.user_message,
            selection_sha256: binding.selection.digest(),
            reason,
        },
    }))
}
pub(super) fn unknown(
    state: &Catalog,
    key: RunKey,
    fence: DispatchFence,
) -> Result<Record, StoreError> {
    terminal(state, key, fence, ModelEndReason::RemoteOutcomeUnknown)
}
pub(super) fn cancel(
    state: &Catalog,
    key: RunKey,
    fence: DispatchFence,
) -> Result<Record, StoreError> {
    let (binding, protocol) = target(state, key)?;
    Ok(Record::ProtocolModel(Write::Cancel {
        target_sha256: protocol.digest(binding),
        key,
        fence,
    }))
}
pub(super) fn apply(
    state: &mut Catalog,
    request: RequestId,
    write: &Write,
) -> Result<Option<Intent>, StoreError> {
    match write {
        Write::Admit {
            admission,
            protocol,
        } => {
            protocol.validate()?;
            let key = admission.binding.key;
            // Existing admission validates exact scoped transcript digest and
            // unique user binding, then queues/arms in the sole core.
            let launch = model::admit(state, admission)?;
            let desk = state
                .desks
                .get_mut(&key.workspace)
                .ok_or(StoreError::CorruptState)?;
            if desk
                .protocol_models
                .insert(key.run, protocol.clone())
                .is_some()
            {
                return Err(StoreError::CorruptState);
            }
            Ok(Some(launch))
        }
        Write::Complete {
            target_sha256,
            completion,
        } => {
            let (model, protocol) = target(state, completion.key)?;
            if protocol.digest(model) != *target_sha256 {
                return Err(StoreError::RequestConflict);
            }
            model::complete_bound(state, request, completion)?;
            Ok(None)
        }
        Write::Terminal { target_sha256, end } => {
            let (model, protocol) = target(state, end.key)?;
            if protocol.digest(model) != *target_sha256 {
                return Err(StoreError::RequestConflict);
            }
            // Only an actual live owner witness can write NotAttempted;
            // replay consumes the historical exact typed terminal fact.
            model::end_bound(state, end)?;
            Ok(None)
        }
        Write::Cancel {
            target_sha256,
            key,
            fence,
        } => {
            let (binding, protocol) = target(state, *key)?;
            if protocol.digest(binding) != *target_sha256 {
                return Err(StoreError::RequestConflict);
            }
            let desk = state
                .desks
                .get(&key.workspace)
                .ok_or(StoreError::CorruptState)?;
            let run = desk.workspace.get(*key)?;
            if run.fence != Some(*fence) {
                return Err(StoreError::Core(CoreError::WrongFence));
            }
            if run.phase != RunPhase::DispatchUncertain || run.cancel_requested {
                return Err(StoreError::Core(CoreError::InvalidPhase));
            }
            // Existing core owns the exact durable cancel latch. No stop
            // intent is fabricated for an uncertain provider dispatch.
            let rev = desk.workspace.revision();
            if state.apply_core(rev, Command::RequestCancel(*key))? != (true, None) {
                return Err(StoreError::CorruptState);
            }
            Ok(None)
        }
    }
}
