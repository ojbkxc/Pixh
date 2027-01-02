//! Test-only unified read dialect. No physical v9 schema, public reader,
//! write mode, migration, provider activation or effect authority. The
//! existing physical decoders remain unchanged; candidate routing chooses
//! their actual canonical record family, not a new serialization.
use super::*;
use std::collections::BTreeSet;

fn dialect_for_tag(tag: u8) -> Result<i64, StoreError> {
    match tag {
        1..=8 => Ok(BODY_VERSION),
        9..=17 => Ok(TEAM_QUEUE_VERSION),
        // 18..22 are private v6 fixture records, never production lineage.
        23..=36 => Ok(PRODUCT_TOOL_VERSION),
        37..=40 => Ok(PROTOCOL_MODEL_VERSION),
        _ => Err(StoreError::CorruptState),
    }
}

fn decode_candidate(
    raw: &[u8],
    state: &Catalog,
    conn: &Connection,
    request: RequestId,
) -> Result<Record, StoreError> {
    let tag = raw.first().copied().ok_or(StoreError::CorruptState)?;
    decode_record(raw, state, conn, request, dialect_for_tag(tag)?)
}

// Independent expected old physical matrix used as an oracle on actual
// valid fixture rows; never used by any production reader/writer.
fn old_tag_allowed(version: i64, tag: u8) -> bool {
    match version {
        2 => matches!(tag, 1..=4),
        3 => matches!(tag, 1..=8),
        4 => matches!(tag, 1..=9),
        5 => matches!(tag, 1..=17),
        6 if cfg!(feature = "tool-execution-rehearsal") => matches!(tag, 1..=22),
        7 => matches!(tag, 1..=17 | 23..=36),
        8 => matches!(tag, 1..=8 | 37..=40),
        _ => false,
    }
}

#[test]
fn unified_candidate_has_exact_tag_family_matrix_without_new_physical_schema() {
    assert!(!known_schema(9));
    for tag in 0..=u8::MAX {
        let expected = match tag {
            1..=8 => Some(BODY_VERSION),
            9..=17 => Some(TEAM_QUEUE_VERSION),
            23..=36 => Some(PRODUCT_TOOL_VERSION),
            37..=40 => Some(PROTOCOL_MODEL_VERSION),
            _ => None,
        };
        assert_eq!(dialect_for_tag(tag).ok(), expected);
        if let Some(version) = expected {
            assert!(old_tag_allowed(version, tag));
        }
    }
    for version in 2..=9 {
        if !known_schema(version) {
            assert!((0..=u8::MAX).all(|tag| !old_tag_allowed(version, tag)));
        }
    }
}

/// Only existing disposable fixtures call this helper. It consumes their
/// exclusive HostProfile, opens the exact existing physical database READ
/// ONLY and compares its old reconstruction with the candidate replay.
/// Original bytes, schema, predecessor backups, body references and digest
/// chain remain unchanged. No SQLite write or physical schema relabel.
pub(super) fn assert_fixture(profile: HostProfile, expected_version: i64, required_tags: &[u8]) {
    let root = profile.root();
    let db = root.join(DB);
    no_backup_sidecars(&db).unwrap();
    let before = private_database_bytes(&db).unwrap();
    let backup = match expected_version {
        7 => Some(root.join(PRE_PROJECT_TOOL_V5_BACKUP)),
        8 => Some(root.join(PRE_PROTOCOL_MODEL_BACKUP)),
        _ => None,
    };
    let backup_before = backup.as_ref().map(|path| {
        no_backup_sidecars(path).unwrap();
        private_database_bytes(path).unwrap()
    });
    let conn = Connection::open_with_flags(
        &db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    conn.pragma_update(None, "trusted_schema", "OFF").unwrap();
    conn.pragma_update(None, "query_only", "ON").unwrap();
    assert_eq!(
        conn.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        APP_ID
    );
    let actual_version = schema_version(&conn).unwrap();
    assert_eq!(actual_version, expected_version);
    let result = replay_existing(&conn, actual_version);
    if actual_version == 6 {
        assert!(matches!(result, Err(StoreError::UnsupportedSchema)));
    } else {
        verify_schema(&conn, actual_version).unwrap();
        check_health(&conn).unwrap();
        let original = reconstruct(&conn).unwrap();
        let (candidate, head, tags) = result.unwrap();
        assert!(candidate == original.0, "candidate state differs");
        assert_eq!(head, original.1);
        assert!(
            required_tags.iter().all(|tag| tags.contains(tag)),
            "fixture omitted required tag family"
        );
    }
    assert_eq!(schema_version(&conn).unwrap(), actual_version);
    drop(conn);
    no_backup_sidecars(&db).unwrap();
    assert!(
        private_database_bytes(&db).unwrap() == before,
        "physical source was modified"
    );
    if let (Some(path), Some(bytes)) = (backup, backup_before) {
        no_backup_sidecars(&path).unwrap();
        assert!(
            private_database_bytes(&path).unwrap() == bytes,
            "original predecessor bytes changed"
        );
    }
}

fn replay_existing(
    conn: &Connection,
    physical_version: i64,
) -> Result<(Catalog, Head, BTreeSet<u8>), StoreError> {
    // The first proof only admits the actual production source dialects
    // under review. It is not a reader of fixture v6 or unknown schemas.
    if !matches!(
        physical_version,
        TEAM_QUEUE_VERSION | PRODUCT_TOOL_VERSION | PROTOCOL_MODEL_VERSION
    ) || schema_version(conn)? != physical_version
    {
        return Err(StoreError::UnsupportedSchema);
    }
    let mut state = Catalog::default();
    let mut head = Head {
        revision: 0,
        entries: 0,
        digest: [0; 32],
    };
    let mut tags = BTreeSet::new();
    let mut referenced = 0u64;
    let mut query=conn.prepare("SELECT seq,request_id,prior_revision,committed_revision,changed,payload,digest FROM request_journal ORDER BY seq")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let seq = unsigned(row.get(0)?)?;
        let request =
            RequestId::new(positive(&row.get::<_, String>(1)?)?).ok_or(StoreError::CorruptState)?;
        let prior = unsigned(row.get(2)?)?;
        let after = unsigned(row.get(3)?)?;
        let changed = match row.get::<_, i64>(4)? {
            0 => false,
            1 => true,
            _ => return Err(StoreError::CorruptState),
        };
        let raw: Vec<u8> = row.get(5)?;
        let recorded: Vec<u8> = row.get(6)?;
        let tag = raw.first().copied().ok_or(StoreError::CorruptState)?;
        let digest = step_digest(head.digest, seq, request, prior, after, changed, &raw);
        if seq != head.entries + 1
            || seq > MAX_ENTRIES
            || prior != head.revision
            || raw.len() > MAX_RECORD
            || recorded.as_slice() != digest.as_slice()
        {
            return Err(StoreError::CorruptState);
        }
        let original = decode_record(&raw, &state, conn, request, physical_version)?;
        let candidate = decode_candidate(&raw, &state, conn, request)?;
        assert!(original == candidate, "candidate decoder changed record");
        assert_eq!(encode_record(&candidate), raw);
        // Check old actual accept/reject guards on valid historical rows,
        // not a fabricated payload. Physical unknown schemas still fail
        // the real opener's schema check, never the candidate.
        for version in 2..=8 {
            if known_schema(version) {
                assert_eq!(
                    decode_record(&raw, &state, conn, request, version).is_ok(),
                    old_tag_allowed(version, tag),
                    "old decoder tag {tag} physical version {version}"
                );
            }
        }
        // Invalid or variable-length records retain exactly the physical
        // parser's behavior for malformed length/trailing bytes. Some
        // textual fields legitimately allow different canonical text.
        let truncated = &raw[..raw.len() - 1];
        assert_eq!(
            decode_candidate(truncated, &state, conn, request).is_ok(),
            decode_record(truncated, &state, conn, request, physical_version).is_ok()
        );
        let mut extra = raw.clone();
        extra.push(0);
        assert_eq!(
            decode_candidate(&extra, &state, conn, request).is_ok(),
            decode_record(&extra, &state, conn, request, physical_version).is_ok()
        );
        for forbidden in [0, 18, 19, 20, 21, 22, 41, 255] {
            let mut wrong = raw.clone();
            wrong[0] = forbidden;
            assert!(decode_candidate(&wrong, &state, conn, request).is_err());
        }
        assert!(decode_candidate(&[], &state, conn, request).is_err());
        if candidate.body_bytes().is_some() {
            referenced = referenced.checked_add(1).ok_or(StoreError::Bound)?;
        }
        let proposal = state
            .propose(request, &candidate)
            .map_err(|_| StoreError::CorruptState)?;
        if proposal.changed != changed || proposal.next.revision != after {
            return Err(StoreError::CorruptState);
        }
        // Pure replay: even an historical launch intent is dropped.
        state = proposal.next;
        head = Head {
            revision: after,
            entries: seq,
            digest,
        };
        tags.insert(tag);
    }
    if head != metadata(conn)? {
        return Err(StoreError::CorruptState);
    }
    let body_count: i64 =
        conn.query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))?;
    if unsigned(body_count)? != referenced
        || conn
            .prepare("PRAGMA foreign_key_check(transcript_body)")?
            .exists([])?
    {
        return Err(StoreError::CorruptState);
    }
    Ok((state, head, tags))
}
