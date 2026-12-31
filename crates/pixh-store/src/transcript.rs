//! Durable text only. No provider, send, dispatch, or renderer authority.
use super::*;
use serde::Serialize;
use std::sync::Arc;

/// A message is bounded by UTF-8 bytes, not characters. Never truncate.
pub const MAX_TRANSCRIPT_TEXT_BYTES: usize = 2000;
pub const MAX_TRANSCRIPT_PAGE: usize = 100;
const _: () = assert!(1 + 3 * 8 + MAX_TRANSCRIPT_TEXT_BYTES <= MAX_RECORD);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranscriptScope {
    pub workspace: WorkspaceId,
    pub epoch: WorkspaceEpoch,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct TranscriptWrite {
    pub(super) scope: TranscriptScope,
    pub(super) reply_to: Option<RequestId>,
    text: String,
}

impl fmt::Debug for TranscriptWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranscriptWrite")
            .field("scope", &self.scope)
            .field("reply_to", &self.reply_to)
            .field("text_bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

impl TranscriptWrite {
    pub(super) fn new(
        scope: TranscriptScope,
        reply_to: Option<RequestId>,
        text: &str,
    ) -> Result<Self, StoreError> {
        if text.len() > MAX_TRANSCRIPT_TEXT_BYTES {
            return Err(StoreError::Bound);
        }
        if text.trim().is_empty() || text.contains('\0') {
            return Err(StoreError::InvalidInput);
        }
        Ok(Self {
            scope,
            reply_to,
            text: text.to_owned(),
        })
    }

    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(4);
        for n in [
            self.scope.workspace.get(),
            self.scope.epoch.get(),
            self.reply_to.map_or(0, RequestId::get),
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(self.text.as_bytes());
    }

    pub(super) fn decode(raw: &[u8]) -> Result<Self, StoreError> {
        if raw.len() < 26 {
            return Err(StoreError::CorruptState);
        }
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(u64_at(raw, 1)?).ok_or(StoreError::CorruptState)?,
            epoch: WorkspaceEpoch::new(u64_at(raw, 9)?).ok_or(StoreError::CorruptState)?,
        };
        let reply_to = RequestId::new(u64_at(raw, 17)?);
        let text = std::str::from_utf8(&raw[25..]).map_err(|_| StoreError::CorruptState)?;
        Self::new(scope, reply_to, text).map_err(|_| StoreError::CorruptState)
    }
}

/// IDs are canonical positive decimal strings. The request ID is also the
/// message ID, from the same global durable ledger as all catalog operations.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptEntry {
    pub id: String,
    pub revision: u64,
    pub role: &'static str,
    pub reply_to: Option<String>,
    pub text: String,
}

impl fmt::Debug for TranscriptEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranscriptEntry")
            .field("id", &self.id)
            .field("revision", &self.revision)
            .field("role", &self.role)
            .field("reply_to", &self.reply_to)
            .field("text_bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub workspace_id: String,
    pub workspace_epoch: String,
    pub revision: u64,
    pub entries: Vec<TranscriptEntry>,
    pub next_after_revision: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranscriptRead {
    pub scope: TranscriptScope,
    pub expected_revision: u64,
    /// Zero starts reading. Otherwise must be a message revision in this scope.
    pub after_revision: u64,
    pub limit: usize,
}

pub(super) type Transcript = Vec<Arc<TranscriptEntry>>;

fn desk(catalog: &Catalog, scope: TranscriptScope) -> Result<&Desk, StoreError> {
    let desk = catalog
        .desks
        .get(&scope.workspace)
        .ok_or(StoreError::WorkspaceNotFound)?;
    if desk.workspace.epoch() != scope.epoch {
        return Err(StoreError::Core(CoreError::ScopeMismatch));
    }
    Ok(desk)
}

/// All text comes from the existing authoritative journal, never a second
/// mutable file/table. Reconstruct calls the same transition with the actual
/// recorded request ID. No intent is emitted, even for an assistant reply.
pub(super) fn append(
    catalog: &mut Catalog,
    request: RequestId,
    write: &TranscriptWrite,
) -> Result<(), StoreError> {
    // Establish exact scope before reading any content.
    let before = desk(catalog, write.scope)?;
    if let Some(reply) = write.reply_to {
        let id = reply.get().to_string();
        if !before
            .transcript
            .iter()
            .any(|entry| entry.id == id && entry.role == "user")
        {
            return Err(StoreError::InvalidInput);
        }
        if before
            .transcript
            .iter()
            .any(|entry| entry.reply_to.as_deref() == Some(id.as_str()))
        {
            return Err(StoreError::RequestConflict);
        }
    }
    let revision = catalog
        .revision
        .checked_add(1)
        .filter(|n| *n <= MAX_REV)
        .ok_or(StoreError::Bound)?;
    let target = catalog
        .desks
        .get_mut(&write.scope.workspace)
        .ok_or(StoreError::CorruptState)?;
    target.transcript.push(Arc::new(TranscriptEntry {
        id: request.get().to_string(),
        revision,
        role: if write.reply_to.is_some() {
            "assistant"
        } else {
            "user"
        },
        reply_to: write.reply_to.map(|id| id.get().to_string()),
        text: write.text.clone(),
    }));
    Ok(())
}

/// Reads use the committed in-memory projection only. They never create a
/// workspace, append a row, renew a receipt, or invoke an execution adapter.
pub(super) fn page(catalog: &Catalog, read: TranscriptRead) -> Result<TranscriptPage, StoreError> {
    if !(1..=MAX_TRANSCRIPT_PAGE).contains(&read.limit) {
        return Err(StoreError::InvalidInput);
    }
    let source = desk(catalog, read.scope)?;
    if read.expected_revision != catalog.revision {
        return Err(StoreError::RevisionConflict);
    }
    let start = if read.after_revision == 0 {
        0
    } else {
        source
            .transcript
            .binary_search_by_key(&read.after_revision, |entry| entry.revision)
            .map_err(|_| StoreError::InvalidInput)?
            + 1
    };
    let end = start
        .saturating_add(read.limit)
        .min(source.transcript.len());
    let entries = source.transcript[start..end]
        .iter()
        .map(|entry| entry.as_ref().clone())
        .collect::<Vec<_>>();
    Ok(TranscriptPage {
        workspace_id: read.scope.workspace.get().to_string(),
        workspace_epoch: read.scope.epoch.get().to_string(),
        revision: catalog.revision,
        next_after_revision: if end < source.transcript.len() {
            entries.last().map(|entry| entry.revision)
        } else {
            None
        },
        entries,
    })
}
