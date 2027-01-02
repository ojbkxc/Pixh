//! Durable text only. No provider, send, dispatch, or renderer authority.
use super::*;
use serde::Serialize;
use std::{collections::BTreeSet, sync::Arc};

/// A message is bounded by UTF-8 bytes, not characters. Never truncate.
pub const MAX_TRANSCRIPT_TEXT_BYTES: usize = 2000;
pub const MAX_TRANSCRIPT_PAGE: usize = 100;
pub const MAX_USER_BODY_BYTES: usize = 64 * 1024;
pub const MAX_REPLY_BODY_BYTES: usize = 256 * 1024;
/// Text-byte budget, not serialized JSON size.
pub const MAX_TRANSCRIPT_PAGE_TEXT_BYTES: usize = 1024 * 1024;
const BODY_HEADER_BYTES: usize = 1 + 4 * 8 + 32;
const _: () = assert!(1 + 3 * 8 + MAX_TRANSCRIPT_TEXT_BYTES <= MAX_RECORD);
const _: () = assert!(BODY_HEADER_BYTES <= MAX_RECORD);
const _: () = assert!(MAX_REPLY_BODY_BYTES <= MAX_TRANSCRIPT_PAGE_TEXT_BYTES);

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
    body: bool,
}

impl fmt::Debug for TranscriptWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranscriptWrite")
            .field("scope", &self.scope)
            .field("reply_to", &self.reply_to)
            .field("text_bytes", &self.text.len())
            .field("body", &self.body)
            .finish_non_exhaustive()
    }
}

impl TranscriptWrite {
    pub(super) fn new(
        scope: TranscriptScope,
        reply_to: Option<RequestId>,
        text: &str,
    ) -> Result<Self, StoreError> {
        Self::bounded(scope, reply_to, text, false)
    }

    pub(super) fn new_body(
        scope: TranscriptScope,
        reply_to: Option<RequestId>,
        text: &str,
    ) -> Result<Self, StoreError> {
        Self::bounded(scope, reply_to, text, true)
    }

    fn bounded(
        scope: TranscriptScope,
        reply_to: Option<RequestId>,
        text: &str,
        body: bool,
    ) -> Result<Self, StoreError> {
        let limit = if !body {
            MAX_TRANSCRIPT_TEXT_BYTES
        } else if reply_to.is_some() {
            MAX_REPLY_BODY_BYTES
        } else {
            MAX_USER_BODY_BYTES
        };
        if text.len() > limit {
            return Err(StoreError::Bound);
        }
        if text.trim().is_empty() || text.contains('\0') {
            return Err(StoreError::InvalidInput);
        }
        Ok(Self {
            scope,
            reply_to,
            text: text.to_owned(),
            body,
        })
    }

    pub(super) fn body_bytes(&self) -> Option<&[u8]> {
        self.body.then_some(self.text.as_bytes())
    }

    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.push(if self.body { 5 } else { 4 });
        for n in [
            self.scope.workspace.get(),
            self.scope.epoch.get(),
            self.reply_to.map_or(0, RequestId::get),
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        if self.body {
            out.extend_from_slice(&(self.text.len() as u64).to_le_bytes());
            out.extend_from_slice(&Sha256::digest(self.text.as_bytes()));
        } else {
            out.extend_from_slice(self.text.as_bytes());
        }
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

    /// The admitted body row has exactly the length and hash referenced by
    /// the authoritative journal. Never materialize an unbounded SQL blob.
    pub(super) fn decode_body(
        raw: &[u8],
        conn: &Connection,
        request: RequestId,
    ) -> Result<Self, StoreError> {
        if raw.len() != BODY_HEADER_BYTES || raw[0] != 5 {
            return Err(StoreError::CorruptState);
        }
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(u64_at(raw, 1)?).ok_or(StoreError::CorruptState)?,
            epoch: WorkspaceEpoch::new(u64_at(raw, 9)?).ok_or(StoreError::CorruptState)?,
        };
        let reply_to = RequestId::new(u64_at(raw, 17)?);
        let length = u64_at(raw, 25)?;
        let max = if reply_to.is_some() {
            MAX_REPLY_BODY_BYTES
        } else {
            MAX_USER_BODY_BYTES
        };
        if length == 0 || length > max as u64 {
            return Err(StoreError::CorruptState);
        }
        let bytes = read_body(conn, request, length)?;
        if Sha256::digest(&bytes)[..] != raw[33..] {
            return Err(StoreError::CorruptState);
        }
        let text = String::from_utf8(bytes).map_err(|_| StoreError::CorruptState)?;
        Self::new_body(scope, reply_to, &text).map_err(|_| StoreError::CorruptState)
    }
}

pub(super) fn read_body(
    conn: &Connection,
    request: RequestId,
    length: u64,
) -> Result<Vec<u8>, StoreError> {
    let request_id = request.get().to_string();
    let sql_length = sql_int(length)?;
    let body = conn
        .prepare_cached("SELECT body FROM transcript_body WHERE request_id=?1 AND length(body)=?2")?
        .query_row(params![request_id, sql_length], |r| r.get::<_, Vec<u8>>(0))
        .optional()?
        .ok_or(StoreError::CorruptState)?;
    if body.len() as u64 != length {
        return Err(StoreError::CorruptState);
    }
    Ok(body)
}

/// Body writes use only the owning CatalogStore's existing transaction.
pub(super) fn insert_body(
    tx: &Transaction<'_>,
    request: RequestId,
    body: &[u8],
) -> Result<(), StoreError> {
    tx.prepare_cached("INSERT INTO transcript_body(request_id,body) VALUES(?1,?2)")?
        .execute(params![request.get().to_string(), body])?;
    verify_body(tx, request, body)
}

pub(super) fn verify_body(
    conn: &Connection,
    request: RequestId,
    body: &[u8],
) -> Result<(), StoreError> {
    if read_body(conn, request, body.len() as u64)?.as_slice() != body {
        return Err(StoreError::CorruptState);
    }
    Ok(())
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

/// Bounded authoritative transcript window. The prior references contain
/// only IDs/revisions of actual earlier user rows, never their text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptReference {
    pub id: String,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptWindow {
    pub workspace_id: String,
    pub workspace_epoch: String,
    pub revision: u64,
    pub entries: Vec<TranscriptEntry>,
    pub previous_before_revision: Option<u64>,
    pub tail: Option<TranscriptReference>,
    pub prior_user_refs: Vec<TranscriptReference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranscriptWindowRead {
    pub scope: TranscriptScope,
    pub expected_revision: u64,
    /// None means latest; otherwise an actual message revision in this
    /// selected scope, exclusive.
    pub before_revision: Option<u64>,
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
    let mut end = start;
    let mut bytes = 0usize;
    for entry in source.transcript.iter().skip(start).take(read.limit) {
        let total = bytes
            .checked_add(entry.text.len())
            .ok_or(StoreError::CorruptState)?;
        if total > MAX_TRANSCRIPT_PAGE_TEXT_BYTES {
            break;
        }
        bytes = total;
        end += 1;
    }
    // Every individual admitted message fits; a non-progressing page means
    // corrupt projection, not a valid empty page with more hidden rows.
    if end == start && start < source.transcript.len() {
        return Err(StoreError::CorruptState);
    }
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

fn reference(entry: &TranscriptEntry) -> TranscriptReference {
    TranscriptReference {
        id: entry.id.clone(),
        revision: entry.revision,
    }
}

/// Selected-scope window, same authoritative projection as forward reads.
/// No schema or context/admission mutation. A split assistant reply edge
/// gets the actual older user identity only, not an invented or hidden body.
pub(super) fn window(
    catalog: &Catalog,
    read: TranscriptWindowRead,
) -> Result<TranscriptWindow, StoreError> {
    if !(1..=MAX_TRANSCRIPT_PAGE).contains(&read.limit) {
        return Err(StoreError::InvalidInput);
    }
    if read.expected_revision != catalog.revision {
        return Err(StoreError::RevisionConflict);
    }
    let source = desk(catalog, read.scope)?;
    if catalog.selected != Some(read.scope.workspace) {
        return Err(StoreError::Core(CoreError::ScopeMismatch));
    }
    let end = match read.before_revision {
        None => source.transcript.len(),
        Some(cursor) => source
            .transcript
            .binary_search_by_key(&cursor, |entry| entry.revision)
            .map_err(|_| StoreError::InvalidInput)?,
    };
    let mut start = end;
    let mut bytes = 0usize;
    for entry in source.transcript[..end].iter().rev().take(read.limit) {
        let total = bytes
            .checked_add(entry.text.len())
            .ok_or(StoreError::CorruptState)?;
        if total > MAX_TRANSCRIPT_PAGE_TEXT_BYTES {
            break;
        }
        bytes = total;
        start -= 1;
    }
    if start == end && end != 0 {
        return Err(StoreError::CorruptState);
    }
    let rows = &source.transcript[start..end];
    let mut users = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut replied = BTreeSet::new();
    let mut needed = BTreeSet::new();
    for entry in rows {
        if !ids.insert(entry.id.as_str()) {
            return Err(StoreError::CorruptState);
        }
        match (entry.role, entry.reply_to.as_deref()) {
            ("user", None) => {
                users.insert(entry.id.as_str());
            }
            ("assistant", Some(reply)) if replied.insert(reply) => {
                if !users.contains(reply) {
                    needed.insert(reply);
                }
            }
            _ => return Err(StoreError::CorruptState),
        }
    }
    // A referenced same-window row must precede its assistant. Never
    // reinterpret a late or non-user row as an external witness.
    if needed.iter().any(|id| ids.contains(id)) {
        return Err(StoreError::CorruptState);
    }
    let mut prior_user_refs = Vec::new();
    if !needed.is_empty() {
        for entry in source.transcript[..start].iter().rev() {
            if needed.remove(entry.id.as_str()) {
                if entry.role != "user" || entry.reply_to.is_some() {
                    return Err(StoreError::CorruptState);
                }
                prior_user_refs.push(reference(entry));
                if needed.is_empty() {
                    break;
                }
            }
        }
        if !needed.is_empty() {
            return Err(StoreError::CorruptState);
        }
        prior_user_refs.reverse();
    }
    Ok(TranscriptWindow {
        workspace_id: read.scope.workspace.get().to_string(),
        workspace_epoch: read.scope.epoch.get().to_string(),
        revision: catalog.revision,
        entries: rows.iter().map(|entry| entry.as_ref().clone()).collect(),
        previous_before_revision: if start > 0 {
            rows.first().map(|entry| entry.revision)
        } else {
            None
        },
        tail: source.transcript.last().map(|entry| reference(entry)),
        prior_user_refs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window_fixture() -> (Catalog, TranscriptScope) {
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(7).unwrap(),
        };
        let catalog = Catalog::default()
            .propose(
                RequestId::new(1).unwrap(),
                &Record::Create {
                    workspace: scope.workspace,
                    epoch: scope.epoch,
                    capacity: 1,
                    title: "Fixture".into(),
                },
            )
            .unwrap()
            .next;
        let catalog = catalog
            .propose(
                RequestId::new(2).unwrap(),
                &Record::Select(Some(scope.workspace)),
            )
            .unwrap()
            .next;
        (catalog, scope)
    }

    #[test]
    fn latest_transcript_window_handles_large_history_and_split_reply_edges() {
        let (mut catalog, scope) = window_fixture();
        let read = |revision, before_revision, limit| TranscriptWindowRead {
            scope,
            expected_revision: revision,
            before_revision,
            limit,
        };
        let empty = window(&catalog, read(catalog.revision, None, 100)).unwrap();
        assert!(empty.entries.is_empty());
        assert_eq!(empty.tail, None);
        assert_eq!(empty.previous_before_revision, None);
        // Synthetic authoritative projection, no 10k SQLite writes or
        // repeated Catalog cloning. Last assistant points well outside the
        // latest page; exact context hashing must not change after reading.
        let desk = catalog.desks.get_mut(&scope.workspace).unwrap();
        for n in 3..=10_005 {
            desk.transcript.push(Arc::new(TranscriptEntry {
                id: n.to_string(),
                revision: n,
                role: if n == 10_004 { "assistant" } else { "user" },
                reply_to: (n == 10_004).then(|| "3".into()),
                text: format!("row {n}"),
            }));
        }
        catalog.revision = 10_010;
        let before = model::context(
            &catalog,
            scope,
            RequestId::new(10_005).unwrap(),
            catalog.revision,
        )
        .unwrap();
        let latest = window(&catalog, read(catalog.revision, None, 100)).unwrap();
        assert_eq!(latest.entries.len(), 100);
        assert_eq!(latest.tail.as_ref().unwrap().id, "10005");
        assert_eq!(latest.tail.as_ref().unwrap().revision, 10_005);
        assert_eq!(latest.revision, 10_010);
        assert_eq!(
            latest.prior_user_refs,
            vec![TranscriptReference {
                id: "3".into(),
                revision: 3
            }]
        );
        let cursor = latest.previous_before_revision.unwrap();
        assert_eq!(cursor, latest.entries[0].revision);
        let prior = window(&catalog, read(catalog.revision, Some(cursor), 100)).unwrap();
        assert_eq!(prior.entries.len(), 100);
        assert_eq!(prior.entries.last().unwrap().revision + 1, cursor);
        assert_eq!(prior.tail, latest.tail);
        assert!(prior.prior_user_refs.is_empty());
        assert_eq!(
            window(&catalog, read(catalog.revision, Some(3), 100))
                .unwrap()
                .entries
                .len(),
            0
        );
        assert!(matches!(
            window(&catalog, read(catalog.revision - 1, None, 100)),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            window(&catalog, read(catalog.revision, Some(10_009), 100)),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            window(&catalog, read(catalog.revision, None, 101)),
            Err(StoreError::InvalidInput)
        ));
        let after = model::context(
            &catalog,
            scope,
            RequestId::new(10_005).unwrap(),
            catalog.revision,
        )
        .unwrap();
        assert_eq!(after, before);
        // Missing witness, even though newest rows remain unchanged.
        catalog
            .desks
            .get_mut(&scope.workspace)
            .unwrap()
            .transcript
            .remove(0);
        assert!(matches!(
            window(&catalog, read(catalog.revision, None, 100)),
            Err(StoreError::CorruptState)
        ));
    }

    #[test]
    fn transcript_window_budget_and_selected_scope_are_strict() {
        let (mut catalog, scope) = window_fixture();
        let desk = catalog.desks.get_mut(&scope.workspace).unwrap();
        for n in 3..=24 {
            desk.transcript.push(Arc::new(TranscriptEntry {
                id: n.to_string(),
                revision: n,
                role: "user",
                reply_to: None,
                text: "x".repeat(MAX_USER_BODY_BYTES),
            }));
        }
        catalog.revision = 30;
        let read = TranscriptWindowRead {
            scope,
            expected_revision: 30,
            before_revision: None,
            limit: 100,
        };
        let latest = window(&catalog, read).unwrap();
        assert_eq!(
            latest.entries.len(),
            MAX_TRANSCRIPT_PAGE_TEXT_BYTES / MAX_USER_BODY_BYTES
        );
        assert_eq!(latest.previous_before_revision, Some(9));
        assert_eq!(latest.entries.last().unwrap().id, "24");
        let prior = window(
            &catalog,
            TranscriptWindowRead {
                before_revision: latest.previous_before_revision,
                ..read
            },
        )
        .unwrap();
        assert_eq!(prior.entries.len(), 6);
        assert_eq!(prior.previous_before_revision, None);
        catalog.selected = None;
        assert!(matches!(
            window(&catalog, read),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
    }

    #[test]
    fn cached_body_read_preserves_length_conversion_error_priority() {
        let conn = Connection::open_in_memory().unwrap();
        let id = RequestId::new(1).unwrap();
        // No table exists: an unrepresentable length must fail before SQL.
        assert!(matches!(
            read_body(&conn, id, u64::MAX),
            Err(StoreError::Bound)
        ));
        assert!(matches!(read_body(&conn, id, 1), Err(StoreError::Sql(_))));
    }

    #[test]
    fn cached_body_statements_preserve_exact_bindings_and_rollback() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        conn.execute_batch(JOURNAL).unwrap();
        conn.execute_batch(BODY_TABLE).unwrap();
        // Synthetic journal parents; this test exercises only the body helpers.
        for n in 1..=4 {
            conn.execute(
                "INSERT INTO request_journal VALUES(?1,?2,0,0,0,x'04',zeroblob(32))",
                params![n, n.to_string()],
            )
            .unwrap();
        }
        let id = |n| RequestId::new(n).unwrap();
        let first = vec![b'a'; MAX_REPLY_BODY_BYTES];
        let second = vec![b'b'; MAX_REPLY_BODY_BYTES];
        let third = vec![b'c'; 2];
        {
            let tx = conn.transaction().unwrap();
            insert_body(&tx, id(1), &first).unwrap();
            insert_body(&tx, id(2), &second).unwrap();
            tx.commit().unwrap();
        }
        // Same prepared SQL but different IDs, lengths and contents.
        for _ in 0..4 {
            verify_body(&conn, id(1), &first).unwrap();
            verify_body(&conn, id(2), &second).unwrap();
            assert!(matches!(
                verify_body(&conn, id(1), &second),
                Err(StoreError::CorruptState)
            ));
            assert!(matches!(
                read_body(&conn, id(1), 2),
                Err(StoreError::CorruptState)
            ));
            assert!(matches!(
                read_body(&conn, id(4), 2),
                Err(StoreError::CorruptState)
            ));
        }
        {
            let tx = conn.transaction().unwrap();
            insert_body(&tx, id(3), &third).unwrap();
            tx.rollback().unwrap();
        }
        assert!(matches!(
            read_body(&conn, id(3), 2),
            Err(StoreError::CorruptState)
        ));
        {
            let tx = conn.transaction().unwrap();
            insert_body(&tx, id(4), &third).unwrap();
            tx.commit().unwrap();
        }
        conn.flush_prepared_statement_cache();
        verify_body(&conn, id(4), &third).unwrap();
        verify_body(&conn, id(1), &first).unwrap();
        verify_body(&conn, id(2), &second).unwrap();
    }
}
