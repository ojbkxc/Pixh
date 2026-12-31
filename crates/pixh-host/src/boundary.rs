//! Authenticated host command boundary and canonical snapshot projection.
//!
//! `HostAuthority` is minted exclusively by `HostService::open` and cannot be
//! cloned or deserialized. Every mutation commits durably to `JournalStore`
//! before mutating in-memory state or emitting an `Intent`.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use pixh_core::{Command, Intent, Review, RunId, RunKey, RunPhase, WorkspaceEpoch, WorkspaceId};

use crate::storage::{
    JournalRecord, JournalStore, MAX_WORKSPACES, command_key, sha256_bytes, validate_title,
};
use crate::{HostError, HostProfile};

static NEXT_SERVICE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostCapabilities {
    pub runtime: bool,
    pub teams: bool,
}

impl Default for HostCapabilities {
    fn default() -> Self {
        Self {
            runtime: false,
            teams: true,
        }
    }
}

/// Opaque, non-cloneable process-local authority token minted by `HostService::open`.
#[derive(Debug)]
pub struct HostAuthority {
    service_id: u64,
    token: [u8; 16],
    revoked: bool,
}

impl HostAuthority {
    fn mint(service_id: u64) -> Self {
        let mut seed = Vec::with_capacity(64);
        seed.extend_from_slice(&service_id.to_le_bytes());
        seed.extend_from_slice(&std::process::id().to_le_bytes());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        seed.extend_from_slice(&nanos.to_le_bytes());
        let instant_debug = format!("{:?}", Instant::now());
        seed.extend_from_slice(instant_debug.as_bytes());
        let digest = sha256_bytes(&seed);
        let mut token = [0u8; 16];
        token.copy_from_slice(&digest[..16]);
        Self {
            service_id,
            token,
            revoked: false,
        }
    }

    pub fn revoke(&mut self) {
        self.revoked = true;
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotWorkspace {
    pub id: String,
    pub workspace_epoch: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotRun {
    pub id: String,
    pub workspace_id: String,
    pub workspace_epoch: String,
    pub phase: &'static str,
    pub cancel_requested: bool,
    pub result_state: &'static str,
}

/// Canonical projection matching `apps/desktop/bridge.mjs::validateSnapshot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSnapshot {
    pub schema: u32,
    pub revision: u64,
    pub workspaces: Vec<SnapshotWorkspace>,
    pub selected_workspace_id: Option<String>,
    pub runs: Vec<SnapshotRun>,
    pub capabilities: HostCapabilities,
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl HostSnapshot {
    /// Serializes this snapshot to exact JSON accepted by `apps/desktop/bridge.mjs`.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "{{\"schema\":{},\"revision\":{},\"workspaces\":[",
            self.schema, self.revision
        );
        for (idx, ws) in self.workspaces.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str("{\"id\":");
            push_json_string(&mut out, &ws.id);
            out.push_str(",\"workspaceEpoch\":");
            push_json_string(&mut out, &ws.workspace_epoch);
            out.push_str(",\"title\":");
            push_json_string(&mut out, &ws.title);
            out.push('}');
        }
        out.push_str("],\"selectedWorkspaceId\":");
        match &self.selected_workspace_id {
            Some(id) => push_json_string(&mut out, id),
            None => out.push_str("null"),
        }
        out.push_str(",\"runs\":[");
        for (idx, run) in self.runs.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str("{\"id\":");
            push_json_string(&mut out, &run.id);
            out.push_str(",\"workspaceId\":");
            push_json_string(&mut out, &run.workspace_id);
            out.push_str(",\"workspaceEpoch\":");
            push_json_string(&mut out, &run.workspace_epoch);
            out.push_str(",\"phase\":");
            push_json_string(&mut out, run.phase);
            let _ = write!(
                out,
                ",\"cancelRequested\":{},\"resultState\":",
                run.cancel_requested
            );
            push_json_string(&mut out, run.result_state);
            out.push('}');
        }
        let _ = write!(
            out,
            "],\"capabilities\":{{\"runtime\":{},\"teams\":{}}}}}",
            self.capabilities.runtime, self.capabilities.teams
        );
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommittedTransition {
    pub revision: u64,
    pub changed: bool,
    pub intent: Option<Intent>,
}

fn phase_str(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Queued => "queued",
        RunPhase::DispatchUncertain => "dispatch-uncertain",
        RunPhase::Running => "running",
        RunPhase::Stopping => "stopping",
        RunPhase::Closed => "closed",
    }
}

fn result_state_str(result_present: bool, review: Review) -> &'static str {
    if !result_present {
        return "none";
    }
    match review {
        Review::Unreviewed => "unreviewed",
        Review::Accepted(_) => "accepted",
        Review::Rejected(_) => "rejected",
    }
}

#[derive(Debug)]
pub struct HostService {
    service_id: u64,
    authority_token: [u8; 16],
    capabilities: HostCapabilities,
    store: JournalStore,
    profile: HostProfile,
}

impl HostService {
    pub fn open(
        profile: HostProfile,
        capabilities: HostCapabilities,
    ) -> Result<(Self, HostAuthority), HostError> {
        let store = JournalStore::open(&profile)?;
        let service_id = NEXT_SERVICE_ID.fetch_add(1, Ordering::Relaxed);
        let auth = HostAuthority::mint(service_id);
        let service = Self {
            service_id,
            authority_token: auth.token,
            capabilities,
            store,
            profile,
        };
        Ok((service, auth))
    }

    /// Explicitly discards an uncommitted `journal-v1.log.next` staging file.
    /// Never replays uncommitted bytes.
    pub fn discard_pending_recovery(profile: &HostProfile) -> Result<bool, HostError> {
        JournalStore::discard_pending_recovery(profile)
    }

    fn verify_authority(&self, auth: &HostAuthority) -> Result<(), HostError> {
        if auth.revoked || auth.service_id != self.service_id || auth.token != self.authority_token
        {
            return Err(HostError::Unauthorized);
        }
        Ok(())
    }

    fn check_revision(&self, expected_revision: u64) -> Result<(), HostError> {
        self.store.ensure_available()?;
        if expected_revision != self.store.revision() {
            return Err(HostError::RevisionConflict);
        }
        Ok(())
    }

    pub fn snapshot(&self, auth: &HostAuthority) -> Result<HostSnapshot, HostError> {
        self.verify_authority(auth)?;
        self.store.ensure_available()?;
        let mut workspaces = Vec::with_capacity(self.store.workspaces().len());
        let mut runs = Vec::new();
        for rec in self.store.workspaces().values() {
            let ws_id = rec.workspace.id().get().to_string();
            let ws_epoch = rec.workspace.epoch().get().to_string();
            workspaces.push(SnapshotWorkspace {
                id: ws_id.clone(),
                workspace_epoch: ws_epoch.clone(),
                title: rec.title.clone(),
            });
            for run in rec.workspace.list() {
                runs.push(SnapshotRun {
                    id: run.key.run.get().to_string(),
                    workspace_id: ws_id.clone(),
                    workspace_epoch: ws_epoch.clone(),
                    phase: phase_str(run.phase),
                    cancel_requested: run.cancel_requested,
                    result_state: result_state_str(run.result_id.is_some(), run.review),
                });
            }
        }
        Ok(HostSnapshot {
            schema: 1,
            revision: self.store.revision(),
            workspaces,
            selected_workspace_id: self
                .store
                .selected_workspace_id()
                .map(|id| id.get().to_string()),
            runs,
            capabilities: self.capabilities,
        })
    }

    pub fn create_workspace(
        &mut self,
        auth: &HostAuthority,
        expected_revision: u64,
        id: WorkspaceId,
        epoch: WorkspaceEpoch,
        title: &str,
        capacity: usize,
    ) -> Result<u64, HostError> {
        self.verify_authority(auth)?;
        self.check_revision(expected_revision)?;
        if self.store.workspaces().contains_key(&id) {
            return Err(HostError::WorkspaceExists);
        }
        if self.store.workspaces().len() >= MAX_WORKSPACES {
            return Err(HostError::InvalidInput);
        }
        let validated_title = validate_title(title)?;
        // Validate capacity before committing to disk.
        let _ = pixh_core::Workspace::new(id, epoch, capacity)?;
        self.store.commit_entry(JournalRecord::CreateWorkspace {
            id,
            epoch,
            capacity,
            title: validated_title,
        })
    }

    pub fn select_workspace(
        &mut self,
        auth: &HostAuthority,
        expected_revision: u64,
        id: Option<WorkspaceId>,
    ) -> Result<u64, HostError> {
        self.verify_authority(auth)?;
        self.check_revision(expected_revision)?;
        if let Some(ws_id) = id
            && !self.store.workspaces().contains_key(&ws_id)
        {
            return Err(HostError::WorkspaceNotFound);
        }
        self.store
            .commit_entry(JournalRecord::SelectWorkspace { id })
    }

    pub fn apply_command(
        &mut self,
        auth: &HostAuthority,
        expected_revision: u64,
        command: Command,
    ) -> Result<CommittedTransition, HostError> {
        self.verify_authority(auth)?;
        self.check_revision(expected_revision)?;
        let key = command_key(command);
        let rec = self
            .store
            .workspaces()
            .get(&key.workspace)
            .ok_or(HostError::WorkspaceNotFound)?;
        let ws_expected_revision = rec.workspace.revision();
        let proposal = rec.workspace.propose(ws_expected_revision, command)?;
        if !proposal.changed() {
            return Ok(CommittedTransition {
                revision: self.store.revision(),
                changed: false,
                intent: None,
            });
        }
        let intent = proposal.intent();
        let new_rev = self.store.commit_entry(JournalRecord::Command {
            workspace_expected_revision: ws_expected_revision,
            command,
        })?;
        Ok(CommittedTransition {
            revision: new_rev,
            changed: true,
            intent,
        })
    }

    pub fn request_cancel(
        &mut self,
        auth: &HostAuthority,
        workspace_id: WorkspaceId,
        workspace_epoch: WorkspaceEpoch,
        run_id: RunId,
        expected_revision: u64,
    ) -> Result<CommittedTransition, HostError> {
        self.verify_authority(auth)?;
        if !self.capabilities.teams {
            return Err(HostError::CapabilitiesDisabled);
        }
        let command = Command::RequestCancel(RunKey {
            workspace: workspace_id,
            epoch: workspace_epoch,
            run: run_id,
        });
        self.apply_command(auth, expected_revision, command)
    }

    pub fn into_profile(self) -> HostProfile {
        self.profile
    }
}
