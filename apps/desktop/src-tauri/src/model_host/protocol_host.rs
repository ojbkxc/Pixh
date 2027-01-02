//! Native-only Anthropic mode owner. Same ModelHost Session lock, one
//! CatalogActor, same runtime worker thread factory, no legacy IPC fallback.
use super::*;
use pixh_provider::registry::protocol::{FreshAnthropicCredential, ProfileDraft};
use pixh_runtime::worker::{NativeRuntimeWorker, ProtocolConsentRequest, ProtocolRunTicket};
use pixh_store::{
    ApprovedAnthropicMetadata, ProtocolActorOperation, ProtocolModelSetupState,
    ProtocolModelStorage, ProtocolProviderSnapshot, ProviderCredentialPolicy, ProviderProtocol,
};
#[derive(Default)]
pub(super) struct ProtocolSession {
    worker: Option<ProtocolOwner>,
    ticket: Option<ProtocolRunTicket>,
}
struct ProtocolOwner {
    worker: NativeRuntimeWorker,
    version: ProviderVersion,
    catalog_revision: u64,
}
impl ProtocolSession {
    pub(super) fn stop(&mut self) -> Result<(), &'static str> {
        self.ticket = None;
        if let Some(owner) = self.worker.take() {
            owner.worker.shutdown().map_err(|_| UNKNOWN)?;
        }
        Ok(())
    }
    fn connected(&self) -> bool {
        self.worker.is_some()
    }
}
fn mode(storage: ProtocolModelStorage) -> &'static str {
    match storage {
        ProtocolModelStorage::BodyV3 => "body-v3",
        ProtocolModelStorage::ProtocolV8 => "protocol-v8",
        ProtocolModelStorage::Unsupported => "unsupported",
    }
}
fn setup_wire(state: ProtocolModelSetupState) -> Value {
    json!({"revision":state.revision,"storage":mode(state.storage),"runtimeEnabled":state.runtime_enabled,
        "unresolvedRuns":state.unresolved_runs})
}
fn exact_state(
    actor: &CatalogActor,
    expected: u64,
    storage: ProtocolModelStorage,
    runtime: Option<bool>,
) -> Result<ProtocolModelSetupState, &'static str> {
    safe_revision(expected)?;
    let state = actor
        .protocol_model_setup_state()
        .map_err(|_| UNAVAILABLE)?;
    if state.revision != expected
        || state.storage != storage
        || runtime.is_some_and(|required| required != state.runtime_enabled)
    {
        return Err(REFUSED);
    }
    Ok(state)
}
fn idle_state(
    actor: &CatalogActor,
    expected: u64,
    storage: ProtocolModelStorage,
    runtime: Option<bool>,
) -> Result<ProtocolModelSetupState, &'static str> {
    let state = exact_state(actor, expected, storage, runtime)?;
    if state.unresolved_runs != 0 {
        return Err(REFUSED);
    }
    Ok(state)
}
fn selected(
    actor: &CatalogActor,
    scope: TranscriptScope,
    expected: u64,
) -> Result<(), &'static str> {
    let snapshot = actor.snapshot().map_err(|_| UNAVAILABLE)?;
    let workspace = scope.workspace.get().to_string();
    let epoch = scope.epoch.get().to_string();
    if snapshot.revision != expected
        || snapshot.selected_workspace_id.as_deref() != Some(workspace.as_str())
        || !snapshot
            .workspaces
            .iter()
            .any(|w| w.id == workspace && w.workspace_epoch == epoch)
    {
        return Err(REFUSED);
    }
    Ok(())
}
fn exact_provider(
    actor: &CatalogActor,
    revision: u64,
    provider_revision: u64,
) -> Result<ProtocolProviderSnapshot, &'static str> {
    safe_revision(provider_revision)?;
    let snapshot = actor
        .protocol_provider_snapshot(revision)
        .map_err(|_| UNAVAILABLE)?;
    if snapshot.revision != provider_revision || snapshot.schema_version != 2 {
        return Err(REFUSED);
    }
    Ok(snapshot)
}
fn no_legacy_or_uncertainty(session: &Session) -> Result<(), &'static str> {
    if session.worker.is_some()
        || session.active_ticket.is_some()
        || session.uncertain
        || session.profile_change_unknown.is_some()
        || session.recovery_unknown.is_some()
    {
        return Err(REFUSED);
    }
    Ok(())
}
impl ModelHost {
    fn protocol_lock(&self) -> Result<std::sync::MutexGuard<'_, Session>, &'static str> {
        self.require_open()?;
        let session = self.session.try_lock().map_err(|_| UNAVAILABLE)?;
        self.require_open()?;
        no_legacy_or_uncertainty(&session)?;
        Ok(session)
    }
    fn protocol_setup(&self) -> Result<Value, &'static str> {
        let session = self.session.try_lock().map_err(|_| UNAVAILABLE)?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let state = actor
            .protocol_model_setup_state()
            .map_err(|_| UNAVAILABLE)?;
        let mut wire = setup_wire(state);
        wire["sessionUncertain"] = session.uncertain.into();
        wire["blockedByPurge"] = self.purge.read().map_err(|_| UNAVAILABLE)?.enabled.into();
        Ok(wire)
    }
    fn protocol_migrate(
        &self,
        window: &WebviewWindow,
        expected: u64,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        if session.protocol.connected() {
            return Err(REFUSED);
        }
        let before = idle_state(actor, expected, ProtocolModelStorage::BodyV3, None)?;
        if self.purge.read().map_err(|_| REFUSED)?.enabled {
            return Err(REFUSED);
        }
        let preview = actor
            .preview_protocol_model_migration(expected)
            .map_err(|_| REFUSED)?;
        let text = ConsentText::protocol_storage(&preview).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            if actor
                .protocol_model_setup_state()
                .map_err(|_| UNAVAILABLE)?
                != before
            {
                return Err(REFUSED);
            }
            return Ok(json!({"status":"denied","setup":setup_wire(before)}));
        }
        if self.purge.read().map_err(|_| REFUSED)?.enabled {
            return Err(REFUSED);
        }
        // Do not reopen generic renderer actions if the commit receipt is
        // lost. Reconciliation is an explicit restart of the verified mode.
        self.mark_protocol_storage();
        let after = actor
            .migrate_protocol_model_for_native_setup(preview)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        if after.revision != expected
            || after.storage != ProtocolModelStorage::ProtocolV8
            || after.runtime_enabled
            || after.unresolved_runs != 0
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"migrated","setup":setup_wire(after)}))
    }
    fn protocol_enable_session(
        &self,
        window: &WebviewWindow,
        expected: u64,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        let before = idle_state(
            actor,
            expected,
            ProtocolModelStorage::ProtocolV8,
            Some(false),
        )?;
        if self.purge.read().map_err(|_| REFUSED)?.enabled {
            return Err(REFUSED);
        }
        let text = ConsentText::protocol_enable(before).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            if actor
                .protocol_model_setup_state()
                .map_err(|_| UNAVAILABLE)?
                != before
            {
                return Err(REFUSED);
            }
            return Ok(json!({"status":"denied","setup":setup_wire(before)}));
        }
        if self.purge.read().map_err(|_| REFUSED)?.enabled {
            return Err(REFUSED);
        }
        let after = actor
            .enable_protocol_model_session_after_host_approval(expected)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        if after.revision != expected
            || after.storage != ProtocolModelStorage::ProtocolV8
            || !after.runtime_enabled
            || after.unresolved_runs != 0
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"enabled","setup":setup_wire(after)}))
    }
    fn protocol_profiles(&self, expected: u64) -> Result<Value, &'static str> {
        // Read-only metadata is allowed only with actual session permission;
        // the dormant startup/setup read never opens or creates provider DB.
        self.require_open()?;
        let session = self.session.try_lock().map_err(|_| UNAVAILABLE)?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        exact_state(
            actor,
            expected,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        let snapshot = actor
            .protocol_provider_snapshot(expected)
            .map_err(|_| UNAVAILABLE)?;
        safe_revision(snapshot.revision)?;
        let active = session.protocol.worker.as_ref();
        let rows:Vec<Value>=snapshot.profiles.iter().map(|row|json!({
            "id":row.version.id.to_string(),"revision":row.version.revision,"model":row.model,
            "protocol":if row.protocol==ProviderProtocol::AnthropicMessages{"anthropic-messages"}else{"openai-chat-completions"},
            "state":state_name(row.state),
            "credentialStatus":if active.is_some_and(|a|a.version==row.version && a.catalog_revision==snapshot.revision){"ready"}else{"missing"}
        })).collect();
        Ok(
            json!({"schemaVersion":snapshot.schema_version,"catalogRevision":snapshot.revision,"profiles":rows,
            "activeProfileId":active.map(|a|a.version.id.to_string()),"activeProfileRevision":active.map(|a|a.version.revision)}),
        )
    }
    fn protocol_upgrade_profiles(
        &self,
        window: &WebviewWindow,
        expected: u64,
        provider_revision: u64,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        if session.protocol.connected() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        idle_state(
            actor,
            expected,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        let preview = actor
            .preview_protocol_provider_migration(expected)
            .map_err(|_| REFUSED)?;
        if preview.provider_revision() != provider_revision {
            return Err(REFUSED);
        }
        let text = ConsentText::protocol_metadata_migration(&preview).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            return Ok(json!({"status":"denied"}));
        }
        let before = preview.before_sha256();
        let count = preview.profile_count();
        let receipt = actor
            .commit_protocol_provider_migration_after_host_approval(preview)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        let after = exact_provider(actor, expected, provider_revision).map_err(|_| {
            session.uncertain = true;
            UNKNOWN
        })?;
        if receipt.revision != provider_revision
            || receipt.before_sha256 != before
            || receipt.profile_count != count
            || after.profiles.len() != count
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"migrated","catalogRevision":receipt.revision}))
    }
    fn protocol_create_profile(
        &self,
        window: &WebviewWindow,
        p: ProtocolCreate,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        if session.protocol.connected() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        idle_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        exact_provider(actor, p.expected_revision, p.expected_catalog_revision)?;
        let draft = ProfileDraft::https(
            ProviderProtocol::AnthropicMessages,
            &p.destination,
            &p.model,
            ProviderCredentialPolicy::FreshAnthropicApiKey,
        )
        .map_err(|_| REFUSED)?;
        let review = draft.review();
        let text = ConsentText::protocol_create(
            review.destination(),
            review.model().as_str(),
            p.expected_revision,
            p.expected_catalog_revision,
        )
        .ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            return Ok(json!({"status":"denied"}));
        }
        let metadata = ApprovedAnthropicMetadata::confirmed_by_host(
            review.destination(),
            review.model().as_str(),
        )
        .map_err(|_| REFUSED)?;
        let receipt = actor
            .create_anthropic_provider_metadata(
                p.expected_revision,
                p.expected_catalog_revision,
                metadata,
            )
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        let verified = exact_provider(actor, p.expected_revision, receipt.catalog_revision)
            .is_ok_and(|snapshot| {
                snapshot.profiles.iter().any(|row| {
                    row.version == receipt.version
                        && row.state == ProfileState::Disabled
                        && row.protocol == ProviderProtocol::AnthropicMessages
                        && row.credential_policy == ProviderCredentialPolicy::FreshAnthropicApiKey
                        && row.model == review.model().as_str()
                })
            });
        if !verified
            || receipt.state != ProfileState::Disabled
            || receipt.version.revision != 1
            || p.expected_catalog_revision.checked_add(1) != Some(receipt.catalog_revision)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"created","catalogRevision":receipt.catalog_revision,"profileId":receipt.version.id.to_string(),"profileRevision":receipt.version.revision}),
        )
    }
    fn protocol_change_profile(
        &self,
        window: &WebviewWindow,
        p: ProtocolChange,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        if session.protocol.connected() {
            return Err(REFUSED);
        }
        let version = provider_version(&p.profile_id, p.profile_revision)?;
        let next = match p.state.as_str() {
            "enabled" => ProfileState::Enabled,
            "disabled" => ProfileState::Disabled,
            "removed" => ProfileState::Removed,
            _ => return Err(REFUSED),
        };
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        idle_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        exact_provider(actor, p.expected_revision, p.expected_catalog_revision)?;
        let preview = actor
            .preview_anthropic_provider_change(
                p.expected_revision,
                p.expected_catalog_revision,
                version,
                ProtocolActorOperation::ChangeState(next),
            )
            .map_err(|_| REFUSED)?;
        let text = ConsentText::protocol_profile_change(&preview).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            return Ok(json!({"status":"denied"}));
        }
        let receipt = actor
            .commit_anthropic_provider_change_after_host_approval(preview)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?
            .commit();
        let verified = exact_provider(actor, p.expected_revision, receipt.catalog_revision)
            .is_ok_and(|snapshot| {
                snapshot.profiles.iter().any(|row| {
                    row.version == receipt.version
                        && row.state == next
                        && row.protocol == ProviderProtocol::AnthropicMessages
                        && row.credential_policy == ProviderCredentialPolicy::FreshAnthropicApiKey
                })
            });
        if !verified
            || receipt.state != next
            || receipt.version.id != version.id
            || version.revision.checked_add(1) != Some(receipt.version.revision)
            || p.expected_catalog_revision.checked_add(1) != Some(receipt.catalog_revision)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"changed","catalogRevision":receipt.catalog_revision,"profileId":receipt.version.id.to_string(),"profileRevision":receipt.version.revision,"state":state_name(next)}),
        )
    }
    fn protocol_activate_profile(
        &self,
        window: &WebviewWindow,
        p: ProtocolActivate,
    ) -> Result<Value, &'static str> {
        let credential = FreshAnthropicCredential::from_native_input(p.credential);
        credential.validate().map_err(|_| REFUSED)?;
        let mut session = self.protocol_lock()?;
        if session.protocol.connected() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        idle_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        exact_provider(actor, p.expected_revision, p.expected_catalog_revision)?;
        // The current protocol worker refuses enabled governance. It must
        // never commit a new generation before proving that safe preflight.
        if self.purge.read().map_err(|_| REFUSED)?.enabled {
            return Err(REFUSED);
        }
        let version = provider_version(&p.profile_id, p.profile_revision)?;
        let preview = actor
            .preview_anthropic_provider_change(
                p.expected_revision,
                p.expected_catalog_revision,
                version,
                ProtocolActorOperation::ActivateGeneration,
            )
            .map_err(|_| REFUSED)?;
        let text = ConsentText::protocol_profile_change(&preview).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            return Ok(json!({"status":"denied"}));
        }
        let receipt = actor
            .commit_anthropic_provider_change_after_host_approval(preview)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        let commit = receipt.commit();
        if commit.state != ProfileState::Enabled
            || commit.version.id != version.id
            || version.revision.checked_add(1) != Some(commit.version.revision)
            || p.expected_catalog_revision.checked_add(1) != Some(commit.catalog_revision)
            || receipt.activation_metadata().is_none()
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        let worker = NativeRuntimeWorker::start_protocol_after_host_approval(
            actor.clone(),
            p.expected_revision,
            commit.catalog_revision,
            commit.version,
            credential,
            Timeouts {
                connect: Duration::from_secs(10),
                idle: Duration::from_secs(20),
                overall: Duration::from_secs(30),
            },
            self.purge.clone(),
        )
        .map_err(|_| {
            session.uncertain = true;
            UNKNOWN
        })?;
        session.protocol.worker = Some(ProtocolOwner {
            worker,
            version: commit.version,
            catalog_revision: commit.catalog_revision,
        });
        Ok(
            json!({"status":"activated","catalogRevision":commit.catalog_revision,"profileId":commit.version.id.to_string(),"profileRevision":commit.version.revision}),
        )
    }
    fn protocol_disconnect(
        &self,
        window: &WebviewWindow,
        p: ProtocolVersionRequest,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        idle_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        let version = provider_version(&p.profile_id, p.profile_revision)?;
        let worker = session.protocol.worker.as_ref().ok_or(REFUSED)?;
        if worker.version != version || worker.catalog_revision != p.expected_catalog_revision {
            return Err(REFUSED);
        }
        let meta = actor
            .current_protocol_activation(p.expected_revision, p.expected_catalog_revision, version)
            .map_err(|_| REFUSED)?;
        let text = ConsentText::protocol_disconnect(&meta).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            return Ok(json!({"status":"denied"}));
        }
        idle_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        actor
            .current_protocol_activation(p.expected_revision, p.expected_catalog_revision, version)
            .map_err(|_| REFUSED)?;
        session.protocol.stop().map_err(|_| {
            session.uncertain = true;
            UNKNOWN
        })?;
        Ok(
            json!({"status":"disconnected","catalogRevision":p.expected_catalog_revision,"profileId":version.id.to_string(),"profileRevision":version.revision}),
        )
    }
    fn protocol_send(
        &self,
        window: &WebviewWindow,
        p: ProtocolSend,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        idle_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        let (workspace, epoch) = scope(&p.workspace_id, &p.workspace_epoch, p.expected_revision)?;
        let scope = TranscriptScope { workspace, epoch };
        let user = request_id(&p.user_message_id)?;
        selected(actor, scope, p.expected_revision)?;
        let version = provider_version(&p.profile_id, p.profile_revision)?;
        let worker = session.protocol.worker.as_ref().ok_or(REFUSED)?;
        if worker.version != version || worker.catalog_revision != p.expected_catalog_revision {
            return Err(REFUSED);
        }
        let handle = worker.worker.handle();
        let prompt = handle
            .preview_protocol_consent(ProtocolConsentRequest {
                scope,
                user_message: user,
                expected_revision: p.expected_revision,
                provider_catalog_revision: p.expected_catalog_revision,
                provider: version,
                max_tokens: p.max_tokens,
            })
            .map_err(|_| REFUSED)?;
        let decision = self.affirmative_while_open(
            ConsentText::protocol_send(prompt.display())
                .ok_or(REFUSED)
                .and_then(|text| self.decision(window, text)),
        );
        if !matches!(decision, Ok(true)) {
            handle
                .dismiss_protocol_consent(prompt)
                .map_err(|_| UNKNOWN)?;
            return decision.map(|_| json!({"status":"denied"}));
        }
        let ticket = match handle.approve_protocol_consent_by_host(prompt) {
            Ok(ticket) => ticket,
            // These mailbox or positive actor refusals are before admission.
            // The runtime maps failed/malformed post-commit receipt to
            // OutcomeUnknown, not one of these typed refusals.
            Err(
                WorkerError::Busy
                | WorkerError::WrongWorker
                | WorkerError::ConsentInactive
                | WorkerError::QueueFull
                | WorkerError::Closed
                | WorkerError::Store(
                    StoreError::RevisionConflict
                    | StoreError::InvalidInput
                    | StoreError::Unauthorized
                    | StoreError::CapabilitiesDisabled,
                ),
            ) => {
                return Ok(json!({"status":"not-attempted"}));
            }
            Err(_) => {
                session.uncertain = true;
                return Err(UNKNOWN);
            }
        };
        let admitted = ticket.admission;
        if admitted.key.workspace != workspace
            || admitted.key.epoch != epoch
            || admitted.user_message != user
            || p.expected_revision.checked_add(1) != Some(admitted.revision)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        session.protocol.ticket = Some(ticket);
        Ok(
            json!({"status":"admitted","revision":admitted.revision,"runId":admitted.key.run.get().to_string(),"userMessageId":user.get().to_string()}),
        )
    }
    fn protocol_status(&self, p: StatusPayload) -> Result<Value, &'static str> {
        // This exact read can reconcile visible state even if ACK was lost;
        // it never clears a sticky unknown session or issues a request.
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        exact_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            None,
        )?;
        let (workspace, epoch) = scope(&p.workspace_id, &p.workspace_epoch, p.expected_revision)?;
        let scope = TranscriptScope { workspace, epoch };
        let user = request_id(&p.user_message_id)?;
        selected(actor, scope, p.expected_revision)?;
        let Some(read) = actor
            .read_protocol_model_for_user(scope, user, p.expected_revision)
            .map_err(|_| UNAVAILABLE)?
        else {
            return Ok(Value::Null);
        };
        let b = &read.model.binding;
        if b.key.workspace != workspace
            || b.key.epoch != epoch
            || b.user_message != user
            || read.model.revision != p.expected_revision
            || read.model.run.key != b.key
        {
            return Err(UNKNOWN);
        }
        Ok(
            json!({"workspaceId":p.workspace_id,"workspaceEpoch":p.workspace_epoch,"userMessageId":p.user_message_id,
            "runId":b.key.run.get().to_string(),"revision":read.model.revision,
            "phase":phase_name(read.model.run.phase),"cancelRequested":read.model.run.cancel_requested,
            "termination":read.model.termination.map(termination_name),"resultMessageId":read.model.run.result_id.map(|r|r.get().to_string()),
            "profileId":b.selection.profile_id.to_string(),"profileRevision":b.selection.profile_revision}),
        )
    }
    fn protocol_cancel(&self, p: CancelPayload) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        exact_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(true),
        )?;
        let (workspace, epoch) = scope(&p.workspace_id, &p.workspace_epoch, p.expected_revision)?;
        selected(
            actor,
            TranscriptScope { workspace, epoch },
            p.expected_revision,
        )?;
        let run = id(&p.run_id).and_then(RunId::new).ok_or(REFUSED)?;
        let worker = session.protocol.worker.as_ref().ok_or(REFUSED)?;
        let receipt = worker
            .worker
            .handle()
            .cancel_protocol_model(
                RunKey {
                    workspace,
                    epoch,
                    run,
                },
                p.expected_revision,
            )
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || p.expected_revision.checked_add(1) != Some(receipt.revision)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(json!({"status":"requested","revision":receipt.revision}))
    }
    fn protocol_recover(
        &self,
        window: &WebviewWindow,
        p: ProtocolRecovery,
    ) -> Result<Value, &'static str> {
        let mut session = self.protocol_lock()?;
        if session.protocol.connected() {
            return Err(REFUSED);
        }
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        exact_state(
            actor,
            p.expected_revision,
            ProtocolModelStorage::ProtocolV8,
            Some(false),
        )?;
        let (workspace, epoch) = scope(&p.workspace_id, &p.workspace_epoch, p.expected_revision)?;
        let run = id(&p.run_id).and_then(RunId::new).ok_or(REFUSED)?;
        let user = request_id(&p.user_message_id)?;
        let key = RunKey {
            workspace,
            epoch,
            run,
        };
        let preview = actor
            .preview_prior_protocol_model_unknown(key, p.expected_revision)
            .map_err(|_| REFUSED)?;
        if preview.readback().model.binding.user_message != user {
            return Err(REFUSED);
        }
        let text = ConsentText::protocol_recovery(&preview).ok_or(REFUSED)?;
        if !self.affirmative_while_open(self.decision(window, text))? {
            return Ok(json!({"status":"denied","revision":p.expected_revision}));
        }
        let receipt = actor
            .close_prior_protocol_model_unknown_after_host_approval(preview)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        let read = actor
            .read_protocol_model(key, receipt.revision)
            .map_err(|_| {
                session.uncertain = true;
                UNKNOWN
            })?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || p.expected_revision.checked_add(1) != Some(receipt.revision)
            || read.model.binding.user_message != user
            || read.model.run.phase != RunPhase::Closed
            || read.model.run.result_id.is_some()
            || read.model.termination != Some(ModelEndReason::RemoteOutcomeUnknown)
        {
            session.uncertain = true;
            return Err(UNKNOWN);
        }
        Ok(
            json!({"status":"closed","revision":receipt.revision,"runId":p.run_id,"userMessageId":p.user_message_id,"termination":"remote-outcome-unknown"}),
        )
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolCreate {
    expected_revision: u64,
    expected_catalog_revision: u64,
    destination: String,
    model: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolVersionRequest {
    expected_revision: u64,
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolChange {
    expected_revision: u64,
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
    state: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolActivate {
    expected_revision: u64,
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
    credential: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolSend {
    expected_revision: u64,
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
    workspace_id: String,
    workspace_epoch: String,
    user_message_id: String,
    max_tokens: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolRecovery {
    expected_revision: u64,
    workspace_id: String,
    workspace_epoch: String,
    user_message_id: String,
    run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolUpgrade {
    expected_revision: u64,
    expected_catalog_revision: u64,
}

fn protocol_owner(
    window: &WebviewWindow,
    host: &State<'_, NativeHost>,
) -> Result<Arc<ModelHost>, &'static str> {
    if !allowed_main(window) {
        return Err(REFUSED);
    }
    Ok(host.model.clone())
}

#[tauri::command]
pub(crate) async fn get_protocol_model_setup(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let _: Empty = parse(&request, &[])?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_setup())
        .await
        .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn migrate_protocol_model_storage(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: EnablePayload = parse(&request, &["expectedRevision"])?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.protocol_migrate(&window, p.expected_revision)
    })
    .await
    .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn enable_protocol_model_runtime(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: EnablePayload = parse(&request, &["expectedRevision"])?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.protocol_enable_session(&window, p.expected_revision)
    })
    .await
    .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn get_protocol_provider_profiles(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: EnablePayload = parse(&request, &["expectedRevision"])?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_profiles(p.expected_revision))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn migrate_protocol_provider_profiles(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolUpgrade = parse(&request, &["expectedRevision", "expectedCatalogRevision"])?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.protocol_upgrade_profiles(&window, p.expected_revision, p.expected_catalog_revision)
    })
    .await
    .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn create_protocol_provider_profile(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolCreate = parse(
        &request,
        &[
            "expectedRevision",
            "expectedCatalogRevision",
            "destination",
            "model",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_create_profile(&window, p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn set_protocol_provider_state(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolChange = parse(
        &request,
        &[
            "expectedRevision",
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "state",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_change_profile(&window, p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn activate_protocol_provider_profile(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolActivate = parse(
        &request,
        &[
            "expectedRevision",
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "credential",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_activate_profile(&window, p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn disconnect_protocol_provider_profile(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolVersionRequest = parse(
        &request,
        &[
            "expectedRevision",
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_disconnect(&window, p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn send_protocol_model_message(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolSend = parse(
        &request,
        &[
            "expectedRevision",
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "workspaceId",
            "workspaceEpoch",
            "userMessageId",
            "maxTokens",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_send(&window, p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn read_protocol_model_run_status(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: StatusPayload = parse(
        &request,
        &[
            "expectedRevision",
            "workspaceId",
            "workspaceEpoch",
            "userMessageId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_status(p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn cancel_protocol_model_run(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: CancelPayload = parse(
        &request,
        &["expectedRevision", "workspaceId", "workspaceEpoch", "runId"],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_cancel(p))
        .await
        .map_err(|_| UNKNOWN)?
}

#[tauri::command]
pub(crate) async fn close_prior_protocol_model_run(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = protocol_owner(&window, &host)?;
    let p: ProtocolRecovery = parse(
        &request,
        &[
            "expectedRevision",
            "workspaceId",
            "workspaceEpoch",
            "userMessageId",
            "runId",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || owner.protocol_recover(&window, p))
        .await
        .map_err(|_| UNKNOWN)?
}
