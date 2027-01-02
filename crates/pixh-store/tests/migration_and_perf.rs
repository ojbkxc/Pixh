use std::fs::{self, DirBuilder, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use pixh_core::{WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{
    CatalogActor, HostCapabilities, MAX_TRANSCRIPT_PAGE, TranscriptEntry, TranscriptRead,
    TranscriptScope, TranscriptWindowRead,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

const CATALOG_FILE: &str = "catalog-v2.sqlite3";
const PAIR_COUNT: usize = 260;
const EXPECTED_ENTRIES: usize = PAIR_COUNT * 2;
const PAGE_SIZE: usize = 75;
const MAX_DB_BYTES_BOUND: u64 = 32 * 1024 * 1024;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pixh-store-migration-perf-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        Self(path)
    }

    fn app_root(&self) -> PathBuf {
        self.0.join("app")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_all_forward(
    actor: &CatalogActor,
    scope: TranscriptScope,
    expected_revision: u64,
    page_size: usize,
) -> Vec<TranscriptEntry> {
    assert!((1..=MAX_TRANSCRIPT_PAGE).contains(&page_size));
    let mut after_revision = 0;
    let mut collected = Vec::new();
    loop {
        let page = actor
            .read_transcript(TranscriptRead {
                scope,
                expected_revision,
                after_revision,
                limit: page_size,
            })
            .unwrap();
        assert_eq!(page.revision, expected_revision);
        collected.extend(page.entries);
        match page.next_after_revision {
            Some(next) => {
                assert!(next > after_revision);
                after_revision = next;
            }
            None => break,
        }
    }
    collected
}

fn read_all_windows(
    actor: &CatalogActor,
    scope: TranscriptScope,
    expected_revision: u64,
    page_size: usize,
) -> (Vec<TranscriptEntry>, usize) {
    assert!((1..=MAX_TRANSCRIPT_PAGE).contains(&page_size));
    let mut before_revision = None;
    let mut chunks = Vec::new();
    let mut prior_ref_edges = 0usize;
    loop {
        let window = actor
            .read_transcript_window(TranscriptWindowRead {
                scope,
                expected_revision,
                before_revision,
                limit: page_size,
            })
            .unwrap();
        assert_eq!(window.revision, expected_revision);
        prior_ref_edges += window.prior_user_refs.len();
        chunks.push(window.entries);
        match window.previous_before_revision {
            Some(prev) => {
                if let Some(current) = before_revision {
                    assert!(prev < current);
                }
                before_revision = Some(prev);
            }
            None => break,
        }
    }
    chunks.reverse();
    let mut collected = Vec::new();
    for chunk in chunks {
        collected.extend(chunk);
    }
    (collected, prior_ref_edges)
}

#[test]
fn transcript_pagination_reopen_consistency_corruption_fail_closed_and_perf() {
    let scratch = Scratch::new();
    let root = scratch.app_root();

    let open_start = Instant::now();
    let profile = HostProfile::open(&root).unwrap();
    let db_path = profile.root().join(CATALOG_FILE);
    let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
    let cold_open_ms = open_start.elapsed().as_secs_f64() * 1000.0;

    let ws_id = WorkspaceId::new(1).unwrap();
    let epoch = WorkspaceEpoch::new(1).unwrap();
    let scope = TranscriptScope {
        workspace: ws_id,
        epoch,
    };
    let rev = actor.create_workspace(0, ws_id, epoch, "Perf", 2).unwrap();
    let mut rev = actor.select_workspace(rev, Some(ws_id)).unwrap();

    let append_start = Instant::now();
    let mut expected = Vec::with_capacity(EXPECTED_ENTRIES);
    for i in 0..PAIR_COUNT {
        let user_text = format!("user message #{i:04}: deterministic pagination check");
        let user_receipt = actor
            .append_user_message_local(rev, scope, &user_text)
            .unwrap();
        rev = user_receipt.revision;
        expected.push((
            user_receipt.request_id.get().to_string(),
            rev,
            "user",
            None,
            user_text,
        ));

        let reply_text = format!("assistant reply #{i:04}: confirmed durable echo");
        let reply_receipt = actor
            .record_confirmed_reply_local(rev, scope, user_receipt.request_id, &reply_text)
            .unwrap();
        rev = reply_receipt.revision;
        expected.push((
            reply_receipt.request_id.get().to_string(),
            rev,
            "assistant",
            Some(user_receipt.request_id.get().to_string()),
            reply_text,
        ));
    }
    let append_ms = append_start.elapsed().as_secs_f64() * 1000.0;

    let read_start = Instant::now();
    let forward = read_all_forward(&actor, scope, rev, PAGE_SIZE);
    let (windowed, prior_ref_edges) = read_all_windows(&actor, scope, rev, PAGE_SIZE);
    let read_ms = read_start.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(forward.len(), EXPECTED_ENTRIES);
    assert_eq!(windowed, forward);
    // Odd page size 75 splits user/assistant pairs across window boundaries.
    assert!(prior_ref_edges > 0);

    for (entry, exp) in forward.iter().zip(expected.iter()) {
        assert_eq!(entry.id, exp.0);
        assert_eq!(entry.revision, exp.1);
        assert_eq!(entry.role, exp.2);
        assert_eq!(entry.reply_to, exp.3);
        assert_eq!(entry.text, exp.4);
    }

    actor.shutdown().unwrap();

    let db_bytes = fs::metadata(&db_path).unwrap().len();
    assert!(db_bytes > 0 && db_bytes < MAX_DB_BYTES_BOUND);

    println!("PIXH_PERF store_cold_open_ms={cold_open_ms:.3}");
    println!("PIXH_PERF store_append_500_ms={append_ms:.3}");
    println!("PIXH_PERF store_paginated_read_ms={read_ms:.3}");
    println!("PIXH_PERF store_db_bytes={db_bytes}");

    assert!(cold_open_ms < 15_000.0, "cold open exceeded sanity bound");
    assert!(append_ms < 60_000.0, "append 520 exceeded sanity bound");
    assert!(read_ms < 15_000.0, "paginated read exceeded sanity bound");

    // Reopen and verify exact consistency (zero lost or duplicated messages).
    let reopened_profile = HostProfile::open(&root).unwrap();
    let reopened = CatalogActor::open(reopened_profile, HostCapabilities::default()).unwrap();
    let reopened_snapshot = reopened.snapshot().unwrap();
    assert_eq!(reopened_snapshot.revision, rev);
    let reopened_forward = read_all_forward(&reopened, scope, rev, PAGE_SIZE);
    let (reopened_windowed, _) = read_all_windows(&reopened, scope, rev, PAGE_SIZE);
    assert_eq!(reopened_forward, forward);
    assert_eq!(reopened_windowed, forward);
    reopened.shutdown().unwrap();

    // Corrupt a separate temp dir copy's SQLite header bytes and verify fail-closed preservation.
    let corrupt_scratch = Scratch::new();
    let corrupt_root = corrupt_scratch.app_root();
    let corrupt_profile = HostProfile::open(&corrupt_root).unwrap();
    let corrupt_db_path = corrupt_profile.root().join(CATALOG_FILE);
    drop(corrupt_profile);

    let mut corrupt_bytes = fs::read(&db_path).unwrap();
    assert!(corrupt_bytes.len() > 16);
    corrupt_bytes[..16].copy_from_slice(b"CORRUPT-HEADER!\0");

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    {
        use std::io::Write;
        let mut file = options.open(&corrupt_db_path).unwrap();
        file.write_all(&corrupt_bytes).unwrap();
        file.sync_all().unwrap();
    }

    let before_corrupt = fs::read(&corrupt_db_path).unwrap();
    let open_res = CatalogActor::open(
        HostProfile::open(&corrupt_root).unwrap(),
        HostCapabilities::default(),
    );
    assert!(open_res.is_err(), "corrupt catalog header must fail closed");
    assert!(
        corrupt_db_path.exists(),
        "corrupt catalog file must not be deleted"
    );
    assert_eq!(
        fs::read(&corrupt_db_path).unwrap(),
        before_corrupt,
        "corrupt catalog bytes must be preserved intact"
    );
}
