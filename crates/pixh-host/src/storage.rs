//! Pure-std, cross-platform, hash-chained durable journal inside `HostProfile`.
//!
//! No external crates are required. Every committed state transition is written
//! to a staging file (`journal-v1.log.next`), synced, atomically moved over the
//! authoritative journal (`journal-v1.log`), and verified by SHA-256 readback
//! before updating in-memory state. Leftover staging files fail closed with
//! `HostError::PendingRecovery` until an operator explicitly discards them.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use pixh_core::{
    Command, DispatchFence, ResultId, ReviewId, RunId, RunKey, Workspace, WorkspaceEpoch,
    WorkspaceId,
};

use crate::{HostError, HostProfile, check_regular_file};

pub(crate) const JOURNAL_FILE: &str = "journal-v1.log";
pub(crate) const JOURNAL_NEXT_FILE: &str = "journal-v1.log.next";
const JOURNAL_MAGIC: &str = "v1";
const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const MAX_JOURNAL_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_WORKSPACES: usize = 1000;
pub(crate) const MAX_TITLE_CHARS: usize = 256;

/// Pure-Rust FIPS 180-4 SHA-256 digest returning 32 raw bytes.
pub(crate) fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for (slot, bytes) in w[..16].iter_mut().zip(chunk.chunks_exact(4)) {
            *slot = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (slot, word) in out.chunks_exact_mut(4).zip(h) {
        slot.copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256_bytes(data))
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn hex_decode(input: &str) -> Result<Vec<u8>, HostError> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return Err(HostError::CorruptState);
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0]).ok_or(HostError::CorruptState)?;
        let lo = hex_nibble(pair[1]).ok_or(HostError::CorruptState)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

pub(crate) fn validate_title(title: &str) -> Result<String, HostError> {
    let trimmed = title.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TITLE_CHARS {
        return Err(HostError::InvalidInput);
    }
    Ok(trimmed.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JournalRecord {
    CreateWorkspace {
        id: WorkspaceId,
        epoch: WorkspaceEpoch,
        capacity: usize,
        title: String,
    },
    SelectWorkspace {
        id: Option<WorkspaceId>,
    },
    Command {
        workspace_expected_revision: u64,
        command: Command,
    },
}

impl JournalRecord {
    fn encode_body(&self) -> String {
        match self {
            Self::CreateWorkspace {
                id,
                epoch,
                capacity,
                title,
            } => format!(
                "create_workspace|{}|{}|{}|{}",
                id.get(),
                epoch.get(),
                capacity,
                hex_encode(title.as_bytes())
            ),
            Self::SelectWorkspace { id } => match id {
                Some(ws) => format!("select_workspace|{}", ws.get()),
                None => "select_workspace|none".to_owned(),
            },
            Self::Command {
                workspace_expected_revision,
                command,
            } => match *command {
                Command::Queue(key) => format!(
                    "cmd|{}|{}|{}|queue|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get()
                ),
                Command::ArmDispatch(key) => format!(
                    "cmd|{}|{}|{}|arm_dispatch|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get()
                ),
                Command::ConfirmStarted { key, fence } => format!(
                    "cmd|{}|{}|{}|confirm_started|{}|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get(),
                    fence.get()
                ),
                Command::ConfirmNoEffect { key, fence } => format!(
                    "cmd|{}|{}|{}|confirm_no_effect|{}|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get(),
                    fence.get()
                ),
                Command::RequestCancel(key) => format!(
                    "cmd|{}|{}|{}|request_cancel|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get()
                ),
                Command::ConfirmExit { key, fence } => format!(
                    "cmd|{}|{}|{}|confirm_exit|{}|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get(),
                    fence.get()
                ),
                Command::RecordResult { key, fence, result } => format!(
                    "cmd|{}|{}|{}|record_result|{}|{}|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get(),
                    fence.get(),
                    result.get()
                ),
                Command::ReviewResult {
                    key,
                    result,
                    reviewer,
                    accept,
                } => format!(
                    "cmd|{}|{}|{}|review_result|{}|{}|{}|{}",
                    key.workspace.get(),
                    key.epoch.get(),
                    workspace_expected_revision,
                    key.run.get(),
                    result.get(),
                    reviewer.get(),
                    u8::from(accept)
                ),
            },
        }
    }

    fn decode_body(body: &str) -> Result<Self, HostError> {
        let parts: Vec<&str> = body.split('|').collect();
        match parts.as_slice() {
            ["create_workspace", id, epoch, capacity, title_hex] => {
                let id = parse_workspace_id(id)?;
                let epoch = parse_epoch(epoch)?;
                let capacity = parse_u64(capacity)? as usize;
                let title_bytes = hex_decode(title_hex)?;
                let title = String::from_utf8(title_bytes).map_err(|_| HostError::CorruptState)?;
                let title = validate_title(&title).map_err(|_| HostError::CorruptState)?;
                Ok(Self::CreateWorkspace {
                    id,
                    epoch,
                    capacity,
                    title,
                })
            }
            ["select_workspace", "none"] => Ok(Self::SelectWorkspace { id: None }),
            ["select_workspace", id] => Ok(Self::SelectWorkspace {
                id: Some(parse_workspace_id(id)?),
            }),
            ["cmd", ws, epoch, rev, kind, rest @ ..] => {
                let key_ws = parse_workspace_id(ws)?;
                let key_epoch = parse_epoch(epoch)?;
                let workspace_expected_revision = parse_u64(rev)?;
                let command = match (*kind, rest) {
                    ("queue", [run]) => Command::Queue(RunKey {
                        workspace: key_ws,
                        epoch: key_epoch,
                        run: parse_run_id(run)?,
                    }),
                    ("arm_dispatch", [run]) => Command::ArmDispatch(RunKey {
                        workspace: key_ws,
                        epoch: key_epoch,
                        run: parse_run_id(run)?,
                    }),
                    ("confirm_started", [run, fence]) => Command::ConfirmStarted {
                        key: RunKey {
                            workspace: key_ws,
                            epoch: key_epoch,
                            run: parse_run_id(run)?,
                        },
                        fence: parse_fence(fence)?,
                    },
                    ("confirm_no_effect", [run, fence]) => Command::ConfirmNoEffect {
                        key: RunKey {
                            workspace: key_ws,
                            epoch: key_epoch,
                            run: parse_run_id(run)?,
                        },
                        fence: parse_fence(fence)?,
                    },
                    ("request_cancel", [run]) => Command::RequestCancel(RunKey {
                        workspace: key_ws,
                        epoch: key_epoch,
                        run: parse_run_id(run)?,
                    }),
                    ("confirm_exit", [run, fence]) => Command::ConfirmExit {
                        key: RunKey {
                            workspace: key_ws,
                            epoch: key_epoch,
                            run: parse_run_id(run)?,
                        },
                        fence: parse_fence(fence)?,
                    },
                    ("record_result", [run, fence, result]) => Command::RecordResult {
                        key: RunKey {
                            workspace: key_ws,
                            epoch: key_epoch,
                            run: parse_run_id(run)?,
                        },
                        fence: parse_fence(fence)?,
                        result: parse_result_id(result)?,
                    },
                    ("review_result", [run, result, reviewer, accept]) => {
                        let accept = match *accept {
                            "0" => false,
                            "1" => true,
                            _ => return Err(HostError::CorruptState),
                        };
                        Command::ReviewResult {
                            key: RunKey {
                                workspace: key_ws,
                                epoch: key_epoch,
                                run: parse_run_id(run)?,
                            },
                            result: parse_result_id(result)?,
                            reviewer: parse_review_id(reviewer)?,
                            accept,
                        }
                    }
                    _ => return Err(HostError::CorruptState),
                };
                Ok(Self::Command {
                    workspace_expected_revision,
                    command,
                })
            }
            _ => Err(HostError::CorruptState),
        }
    }
}

fn parse_u64(raw: &str) -> Result<u64, HostError> {
    if raw.is_empty() || (raw.len() > 1 && raw.starts_with('0')) {
        return Err(HostError::CorruptState);
    }
    raw.parse::<u64>().map_err(|_| HostError::CorruptState)
}

fn parse_workspace_id(raw: &str) -> Result<WorkspaceId, HostError> {
    WorkspaceId::new(parse_u64(raw)?).ok_or(HostError::CorruptState)
}

fn parse_epoch(raw: &str) -> Result<WorkspaceEpoch, HostError> {
    WorkspaceEpoch::new(parse_u64(raw)?).ok_or(HostError::CorruptState)
}

fn parse_run_id(raw: &str) -> Result<RunId, HostError> {
    RunId::new(parse_u64(raw)?).ok_or(HostError::CorruptState)
}

fn parse_result_id(raw: &str) -> Result<ResultId, HostError> {
    ResultId::new(parse_u64(raw)?).ok_or(HostError::CorruptState)
}

fn parse_review_id(raw: &str) -> Result<ReviewId, HostError> {
    ReviewId::new(parse_u64(raw)?).ok_or(HostError::CorruptState)
}

fn parse_fence(raw: &str) -> Result<DispatchFence, HostError> {
    DispatchFence::from_persisted(parse_u64(raw)?).ok_or(HostError::CorruptState)
}

pub(crate) fn command_key(command: Command) -> RunKey {
    match command {
        Command::Queue(key) | Command::ArmDispatch(key) | Command::RequestCancel(key) => key,
        Command::ConfirmStarted { key, .. }
        | Command::ConfirmNoEffect { key, .. }
        | Command::ConfirmExit { key, .. }
        | Command::RecordResult { key, .. }
        | Command::ReviewResult { key, .. } => key,
    }
}

fn chain_digest(prev_hash: &str, revision: u64, body: &str) -> String {
    let mut preimage = String::with_capacity(prev_hash.len() + body.len() + 24);
    preimage.push_str(prev_hash);
    preimage.push('|');
    preimage.push_str(&revision.to_string());
    preimage.push('|');
    preimage.push_str(body);
    sha256_hex(preimage.as_bytes())
}

fn journal_path(root: &Path) -> PathBuf {
    root.join(JOURNAL_FILE)
}

fn journal_next_path(root: &Path) -> PathBuf {
    root.join(JOURNAL_NEXT_FILE)
}

fn read_verified_file(path: &Path) -> Result<Option<Vec<u8>>, HostError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    check_regular_file(&meta)?;
    if meta.len() > MAX_JOURNAL_BYTES {
        return Err(HostError::CorruptState);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT
        options.custom_flags(0x0020_0000);
    }
    let mut file = options.open(path)?;
    let opened_meta = file.metadata()?;
    check_regular_file(&opened_meta)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.dev() != opened_meta.dev() || meta.ino() != opened_meta.ino() {
            return Err(HostError::UnsafeProfile);
        }
    }
    let mut bytes = Vec::with_capacity(opened_meta.len() as usize);
    (&mut file)
        .take(MAX_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if (bytes.len() as u64) > MAX_JOURNAL_BYTES {
        return Err(HostError::CorruptState);
    }
    Ok(Some(bytes))
}

fn sync_dir(root: &Path) -> Result<(), HostError> {
    #[cfg(unix)]
    {
        File::open(root)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = root;
    }
    Ok(())
}

fn write_staging_file(path: &Path, bytes: &[u8]) -> Result<(), HostError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT
        options.custom_flags(0x0020_0000);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn atomic_replace(next: &Path, live: &Path, root: &Path) -> Result<(), HostError> {
    fs::rename(next, live)?;
    sync_dir(root)?;
    Ok(())
}

#[cfg(windows)]
fn atomic_replace(next: &Path, live: &Path, _root: &Path) -> Result<(), HostError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    unsafe extern "system" {
        fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
    }

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    let src = to_wide(next.as_os_str());
    let dst = to_wide(live.as_os_str());
    // SAFETY: Both slices are valid NUL-terminated UTF-16 buffers outliving the call.
    let ok = unsafe {
        MoveFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(crate) struct WorkspaceRecord {
    pub(crate) title: String,
    pub(crate) workspace: Workspace,
}

#[derive(Debug)]
pub(crate) struct JournalStore {
    root: PathBuf,
    revision: u64,
    chain_hash: String,
    raw_bytes: Vec<u8>,
    poisoned: bool,
    workspaces: BTreeMap<WorkspaceId, WorkspaceRecord>,
    selected_workspace_id: Option<WorkspaceId>,
}

impl JournalStore {
    pub(crate) fn open(profile: &HostProfile) -> Result<Self, HostError> {
        let root = profile.root().to_path_buf();
        let next = journal_next_path(&root);
        match fs::symlink_metadata(&next) {
            Ok(meta) => {
                check_regular_file(&meta)?;
                return Err(HostError::PendingRecovery);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }

        let live = journal_path(&root);
        let raw_bytes = read_verified_file(&live)?.unwrap_or_default();
        let mut store = Self {
            root,
            revision: 0,
            chain_hash: GENESIS_HASH.to_owned(),
            raw_bytes: Vec::new(),
            poisoned: false,
            workspaces: BTreeMap::new(),
            selected_workspace_id: None,
        };

        if !raw_bytes.is_empty() {
            let text = std::str::from_utf8(&raw_bytes).map_err(|_| HostError::CorruptState)?;
            if !text.ends_with('\n') {
                return Err(HostError::CorruptState);
            }
            for line in text.lines() {
                let Some((magic, rest)) = line.split_once('|') else {
                    return Err(HostError::CorruptState);
                };
                if magic != JOURNAL_MAGIC {
                    return Err(HostError::CorruptState);
                }
                let Some((rev_str, rest)) = rest.split_once('|') else {
                    return Err(HostError::CorruptState);
                };
                let Some((hash, body)) = rest.split_once('|') else {
                    return Err(HostError::CorruptState);
                };
                let rev = parse_u64(rev_str)?;
                let expected_rev = store
                    .revision
                    .checked_add(1)
                    .ok_or(HostError::CorruptState)?;
                if rev != expected_rev {
                    return Err(HostError::CorruptState);
                }
                let expected_hash = chain_digest(&store.chain_hash, rev, body);
                if hash != expected_hash {
                    return Err(HostError::CorruptState);
                }
                let record = JournalRecord::decode_body(body)?;
                store.apply_in_memory(&record, true)?;
                store.revision = rev;
                store.chain_hash = expected_hash;
            }
            store.raw_bytes = raw_bytes;
        }
        Ok(store)
    }

    pub(crate) fn discard_pending_recovery(profile: &HostProfile) -> Result<bool, HostError> {
        let next = journal_next_path(profile.root());
        match fs::symlink_metadata(&next) {
            Ok(meta) => {
                check_regular_file(&meta)?;
                fs::remove_file(&next)?;
                sync_dir(profile.root())?;
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub(crate) fn ensure_available(&self) -> Result<(), HostError> {
        if self.poisoned {
            return Err(HostError::PendingRecovery);
        }
        Ok(())
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn workspaces(&self) -> &BTreeMap<WorkspaceId, WorkspaceRecord> {
        &self.workspaces
    }

    pub(crate) fn selected_workspace_id(&self) -> Option<WorkspaceId> {
        self.selected_workspace_id
    }

    fn apply_in_memory(
        &mut self,
        record: &JournalRecord,
        replaying: bool,
    ) -> Result<(), HostError> {
        match record {
            JournalRecord::CreateWorkspace {
                id,
                epoch,
                capacity,
                title,
            } => {
                if self.workspaces.contains_key(id) {
                    return Err(if replaying {
                        HostError::CorruptState
                    } else {
                        HostError::WorkspaceExists
                    });
                }
                if self.workspaces.len() >= MAX_WORKSPACES {
                    return Err(if replaying {
                        HostError::CorruptState
                    } else {
                        HostError::InvalidInput
                    });
                }
                let ws = Workspace::new(*id, *epoch, *capacity).map_err(|e| {
                    if replaying {
                        HostError::CorruptState
                    } else {
                        HostError::Core(e)
                    }
                })?;
                self.workspaces.insert(
                    *id,
                    WorkspaceRecord {
                        title: title.clone(),
                        workspace: ws,
                    },
                );
            }
            JournalRecord::SelectWorkspace { id } => {
                if let Some(ws_id) = id
                    && !self.workspaces.contains_key(ws_id)
                {
                    return Err(if replaying {
                        HostError::CorruptState
                    } else {
                        HostError::WorkspaceNotFound
                    });
                }
                self.selected_workspace_id = *id;
            }
            JournalRecord::Command {
                workspace_expected_revision,
                command,
            } => {
                let key = command_key(*command);
                let rec = self.workspaces.get_mut(&key.workspace).ok_or({
                    if replaying {
                        HostError::CorruptState
                    } else {
                        HostError::WorkspaceNotFound
                    }
                })?;
                let next_ws = rec
                    .workspace
                    .replay(*workspace_expected_revision, *command)
                    .map_err(|e| {
                        if replaying {
                            HostError::CorruptState
                        } else {
                            HostError::Core(e)
                        }
                    })?;
                rec.workspace = next_ws;
            }
        }
        Ok(())
    }

    pub(crate) fn commit_entry(&mut self, record: JournalRecord) -> Result<u64, HostError> {
        self.commit_entry_inner(record, || Ok(()))
    }

    // The production closure is a no-op. The private unit test injects an
    // acknowledgement failure AFTER actual atomic replacement to prove the
    // old in-memory revision cannot overwrite committed disk history.
    fn commit_entry_inner(
        &mut self,
        record: JournalRecord,
        after_replace: impl FnOnce() -> Result<(), HostError>,
    ) -> Result<u64, HostError> {
        self.ensure_available()?;
        let next_rev = self
            .revision
            .checked_add(1)
            .ok_or(HostError::RevisionConflict)?;
        let body = record.encode_body();
        let next_hash = chain_digest(&self.chain_hash, next_rev, &body);
        let line = format!("{JOURNAL_MAGIC}|{next_rev}|{next_hash}|{body}\n");

        let candidate_len = (self.raw_bytes.len() as u64)
            .checked_add(line.len() as u64)
            .ok_or(HostError::CorruptState)?;
        if candidate_len > MAX_JOURNAL_BYTES {
            return Err(HostError::InvalidInput);
        }

        let mut candidate = Vec::with_capacity(candidate_len as usize);
        candidate.extend_from_slice(&self.raw_bytes);
        candidate.extend_from_slice(line.as_bytes());
        let candidate_digest = sha256_hex(&candidate);

        let next = journal_next_path(&self.root);
        let live = journal_path(&self.root);
        // From the first create/write onward, any error may leave a pending
        // staging file or a replaced durable live file. Never permit another
        // mutation or stale snapshot until exact reopen/recovery.
        self.poisoned = true;
        write_staging_file(&next, &candidate)?;
        atomic_replace(&next, &live, &self.root)?;
        after_replace()?;

        let readback = read_verified_file(&live)?.ok_or(HostError::CorruptState)?;
        if sha256_hex(&readback) != candidate_digest {
            return Err(HostError::CorruptState);
        }

        self.apply_in_memory(&record, false)?;
        self.revision = next_rev;
        self.chain_hash = next_hash;
        self.raw_bytes = candidate;
        self.poisoned = false;
        Ok(next_rev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_live_journal_ack_failure_poison_prevents_stale_overwrite() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let root = loop {
            let p = temp.join(format!(
                "pixh-journal-poison-fixture-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = crate::private_dir_builder();
            match builder.create(&p) {
                Ok(()) => break p,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("private poison fixture unavailable: {e}"),
            }
        };
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let scratch = Cleanup(root);
        let profile = HostProfile::open(&scratch.0).unwrap();
        let mut store = JournalStore::open(&profile).unwrap();
        let first = JournalRecord::CreateWorkspace {
            id: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
            capacity: 1,
            title: "First".into(),
        };
        assert!(matches!(
            store.commit_entry_inner(first, || Err(HostError::Io(std::io::Error::other(
                "fixed postreplace acknowledgement failure"
            )))),
            Err(HostError::Io(_))
        ));
        assert_eq!(store.revision(), 0); // memory intentionally unchanged
        assert!(matches!(
            store.ensure_available(),
            Err(HostError::PendingRecovery)
        ));
        let live = read_verified_file(&journal_path(profile.root()))
            .unwrap()
            .unwrap();
        assert!(matches!(
            store.commit_entry(JournalRecord::CreateWorkspace {
                id: WorkspaceId::new(2).unwrap(),
                epoch: WorkspaceEpoch::new(1).unwrap(),
                capacity: 1,
                title: "Second".into()
            }),
            Err(HostError::PendingRecovery)
        ));
        assert_eq!(
            read_verified_file(&journal_path(profile.root()))
                .unwrap()
                .unwrap(),
            live
        );
        drop(store);
        let reopened = JournalStore::open(&profile).unwrap();
        assert_eq!(reopened.revision(), 1);
        assert!(
            reopened
                .workspaces()
                .contains_key(&WorkspaceId::new(1).unwrap())
        );
        assert!(
            !reopened
                .workspaces()
                .contains_key(&WorkspaceId::new(2).unwrap())
        );
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
}
