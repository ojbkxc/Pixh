//! Structured agent workspace tool contracts, strict fail-closed call parsing,
//! one-shot approval and disclosure broker, and deterministic CAS patch previews.
//!
//! No filesystem IO, subprocess execution, network access, or UI consent flows
//! live here. A trusted native host owns both the `WorkspaceToolBroker` and the
//! actual executor (`pixh-project` / git adapter) and must never accept
//! renderer-fabricated tool results.
use crate::{ToolDescriptor, opaque_id};
use pixh_core::RunKey;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

pub const TOOL_PROJECT_LIST: &str = "project_list";
pub const TOOL_PROJECT_READ: &str = "project_read";
pub const TOOL_PROJECT_SEARCH: &str = "project_search";
pub const TOOL_PROJECT_GIT_STATUS: &str = "project_git_status";
pub const TOOL_PROJECT_GIT_DIFF: &str = "project_git_diff";
pub const TOOL_PROJECT_PROPOSE_PATCH: &str = "project_propose_patch";

pub const MAX_WORKSPACE_CALL_BYTES: usize = 128 * 1024;
pub const MAX_WORKSPACE_ARGUMENTS_BYTES: usize = 96 * 1024;
pub const MAX_WORKSPACE_OUTPUT_BYTES: usize = 64 * 1024;
pub const MAX_READ_BYTES: usize = 64 * 1024;
pub const MAX_PATCH_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_DIFF_BYTES: usize = 64 * 1024;
pub const MAX_PATH_COMPONENTS: usize = 16;
pub const MAX_PATH_BYTES: usize = 2048;
pub const MAX_SEARCH_QUERY_BYTES: usize = 256;
pub const MAX_SEARCH_MATCHES: usize = 100;
pub const MAX_SEARCH_DEPTH: usize = 8;
pub const MAX_BROKER_RECORDS: usize = 1024;

const LIST_SCHEMA: &str = r#"{"type":"object","properties":{"components":{"type":"array","items":{"type":"string"},"maxItems":16}},"additionalProperties":false}"#;
const READ_SCHEMA: &str = r#"{"type":"object","properties":{"components":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":16},"max_bytes":{"type":"integer","minimum":1,"maximum":65536}},"required":["components"],"additionalProperties":false}"#;
const SEARCH_SCHEMA: &str = r#"{"type":"object","properties":{"root_components":{"type":"array","items":{"type":"string"},"maxItems":16},"pattern":{"type":"string","minLength":1,"maxLength":256},"case_sensitive":{"type":"boolean"},"max_matches":{"type":"integer","minimum":1,"maximum":100},"max_depth":{"type":"integer","minimum":0,"maximum":8}},"required":["pattern"],"additionalProperties":false}"#;
const GIT_STATUS_SCHEMA: &str = r#"{"type":"object","properties":{},"additionalProperties":false}"#;
const GIT_DIFF_SCHEMA: &str = r#"{"type":"object","properties":{"components":{"type":"array","items":{"type":"string"},"maxItems":16},"staged":{"type":"boolean"}},"additionalProperties":false}"#;
const PROPOSE_PATCH_SCHEMA: &str = r#"{"type":"object","properties":{"components":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":16},"expected_base_sha256":{"type":"string","minLength":64,"maxLength":64,"pattern":"^[0-9a-fA-F]{64}$"},"replacement_text":{"type":"string","maxLength":65536}},"required":["components","expected_base_sha256","replacement_text"],"additionalProperties":false}"#;

const WORKSPACE_TOOL_DESCRIPTORS: [ToolDescriptor; 6] = [
    ToolDescriptor {
        name: TOOL_PROJECT_LIST,
        input_schema: LIST_SCHEMA,
        read_only: true,
        max_output_bytes: MAX_WORKSPACE_OUTPUT_BYTES,
    },
    ToolDescriptor {
        name: TOOL_PROJECT_READ,
        input_schema: READ_SCHEMA,
        read_only: true,
        max_output_bytes: MAX_WORKSPACE_OUTPUT_BYTES,
    },
    ToolDescriptor {
        name: TOOL_PROJECT_SEARCH,
        input_schema: SEARCH_SCHEMA,
        read_only: true,
        max_output_bytes: MAX_WORKSPACE_OUTPUT_BYTES,
    },
    ToolDescriptor {
        name: TOOL_PROJECT_GIT_STATUS,
        input_schema: GIT_STATUS_SCHEMA,
        read_only: true,
        max_output_bytes: MAX_WORKSPACE_OUTPUT_BYTES,
    },
    ToolDescriptor {
        name: TOOL_PROJECT_GIT_DIFF,
        input_schema: GIT_DIFF_SCHEMA,
        read_only: true,
        max_output_bytes: MAX_WORKSPACE_OUTPUT_BYTES,
    },
    ToolDescriptor {
        name: TOOL_PROJECT_PROPOSE_PATCH,
        input_schema: PROPOSE_PATCH_SCHEMA,
        read_only: false,
        max_output_bytes: MAX_WORKSPACE_OUTPUT_BYTES,
    },
];

pub fn workspace_tool_descriptors() -> &'static [ToolDescriptor] {
    &WORKSPACE_TOOL_DESCRIPTORS
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceToolError {
    InvalidCall,
    UnknownTool,
    InvalidArguments,
    InvalidPath,
    InvalidDigest,
    InvalidScope,
    InvalidTtl,
    Unauthorized,
    ScopeMismatch,
    Expired,
    Replay,
    Capacity,
    TooLarge,
    NonText,
    BaseHashMismatch,
    OutputMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceToolAction {
    List {
        components: Vec<String>,
    },
    Read {
        components: Vec<String>,
        max_bytes: usize,
    },
    Search {
        root_components: Vec<String>,
        pattern: String,
        case_sensitive: bool,
        max_matches: usize,
        max_depth: usize,
    },
    GitStatus,
    GitDiff {
        components: Vec<String>,
        staged: bool,
    },
    ProposePatch {
        components: Vec<String>,
        expected_base_sha256: [u8; 32],
        replacement_text: String,
    },
}

impl WorkspaceToolAction {
    pub fn tool_name(&self) -> &'static str {
        match self {
            Self::List { .. } => TOOL_PROJECT_LIST,
            Self::Read { .. } => TOOL_PROJECT_READ,
            Self::Search { .. } => TOOL_PROJECT_SEARCH,
            Self::GitStatus => TOOL_PROJECT_GIT_STATUS,
            Self::GitDiff { .. } => TOOL_PROJECT_GIT_DIFF,
            Self::ProposePatch { .. } => TOOL_PROJECT_PROPOSE_PATCH,
        }
    }

    pub fn is_read_only(&self) -> bool {
        !matches!(self, Self::ProposePatch { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedWorkspaceCall {
    id: String,
    action: WorkspaceToolAction,
    request_sha256: [u8; 32],
}

impl ParsedWorkspaceCall {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn tool_name(&self) -> &'static str {
        self.action.tool_name()
    }

    pub fn is_read_only(&self) -> bool {
        self.action.is_read_only()
    }

    pub fn action(&self) -> &WorkspaceToolAction {
        &self.action
    }

    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }

    pub fn binding_digest(&self, run_key: RunKey, project_grant_id: u64) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(b"PIXH/workspace-tool-binding/v1\0");
        hasher.update(run_key.workspace.get().to_le_bytes());
        hasher.update(run_key.epoch.get().to_le_bytes());
        hasher.update(run_key.run.get().to_le_bytes());
        hasher.update(project_grant_id.to_le_bytes());
        hasher.update((self.id.len() as u64).to_le_bytes());
        hasher.update(self.id.as_bytes());
        hasher.update((self.tool_name().len() as u64).to_le_bytes());
        hasher.update(self.tool_name().as_bytes());
        hasher.update(self.request_sha256);
        hasher.finalize().into()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCall {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    function: WireFunction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFunction {
    name: String,
    arguments: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    #[serde(default)]
    components: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    components: Vec<String>,
    max_bytes: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    #[serde(default)]
    root_components: Vec<String>,
    pattern: String,
    #[serde(default)]
    case_sensitive: bool,
    max_matches: Option<usize>,
    max_depth: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitStatusArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitDiffArgs {
    #[serde(default)]
    components: Vec<String>,
    #[serde(default)]
    staged: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposePatchArgs {
    components: Vec<String>,
    expected_base_sha256: String,
    replacement_text: String,
}

/// Strictly parse a complete provider-style workspace tool call JSON payload.
/// Rejects unknown fields, invalid IDs, unsafe path components, out-of-range
/// bounds, and malformed SHA-256 hex digests.
pub fn parse_workspace_tool_call(bytes: &[u8]) -> Result<ParsedWorkspaceCall, WorkspaceToolError> {
    if bytes.is_empty() || bytes.len() > MAX_WORKSPACE_CALL_BYTES {
        return Err(WorkspaceToolError::InvalidCall);
    }
    let wire: WireCall =
        serde_json::from_slice(bytes).map_err(|_| WorkspaceToolError::InvalidCall)?;
    if wire.kind != "function" || !opaque_id(&wire.id) {
        return Err(WorkspaceToolError::InvalidCall);
    }
    if wire.function.arguments.is_empty()
        || wire.function.arguments.len() > MAX_WORKSPACE_ARGUMENTS_BYTES
    {
        return Err(WorkspaceToolError::InvalidArguments);
    }

    let action = match wire.function.name.as_str() {
        TOOL_PROJECT_LIST => {
            let args: ListArgs = serde_json::from_str(&wire.function.arguments)
                .map_err(|_| WorkspaceToolError::InvalidArguments)?;
            validate_relative_components(&args.components, true)?;
            WorkspaceToolAction::List {
                components: args.components,
            }
        }
        TOOL_PROJECT_READ => {
            let args: ReadArgs = serde_json::from_str(&wire.function.arguments)
                .map_err(|_| WorkspaceToolError::InvalidArguments)?;
            validate_relative_components(&args.components, false)?;
            let max_bytes = args.max_bytes.unwrap_or(MAX_READ_BYTES);
            if max_bytes == 0 || max_bytes > MAX_READ_BYTES {
                return Err(WorkspaceToolError::InvalidArguments);
            }
            WorkspaceToolAction::Read {
                components: args.components,
                max_bytes,
            }
        }
        TOOL_PROJECT_SEARCH => {
            let args: SearchArgs = serde_json::from_str(&wire.function.arguments)
                .map_err(|_| WorkspaceToolError::InvalidArguments)?;
            validate_relative_components(&args.root_components, true)?;
            if args.pattern.is_empty()
                || args.pattern.len() > MAX_SEARCH_QUERY_BYTES
                || args.pattern.chars().any(char::is_control)
            {
                return Err(WorkspaceToolError::InvalidArguments);
            }
            let max_matches = args.max_matches.unwrap_or(MAX_SEARCH_MATCHES);
            if max_matches == 0 || max_matches > MAX_SEARCH_MATCHES {
                return Err(WorkspaceToolError::InvalidArguments);
            }
            let max_depth = args.max_depth.unwrap_or(MAX_SEARCH_DEPTH);
            if max_depth > MAX_SEARCH_DEPTH {
                return Err(WorkspaceToolError::InvalidArguments);
            }
            WorkspaceToolAction::Search {
                root_components: args.root_components,
                pattern: args.pattern,
                case_sensitive: args.case_sensitive,
                max_matches,
                max_depth,
            }
        }
        TOOL_PROJECT_GIT_STATUS => {
            let _args: GitStatusArgs = serde_json::from_str(&wire.function.arguments)
                .map_err(|_| WorkspaceToolError::InvalidArguments)?;
            WorkspaceToolAction::GitStatus
        }
        TOOL_PROJECT_GIT_DIFF => {
            let args: GitDiffArgs = serde_json::from_str(&wire.function.arguments)
                .map_err(|_| WorkspaceToolError::InvalidArguments)?;
            validate_relative_components(&args.components, true)?;
            WorkspaceToolAction::GitDiff {
                components: args.components,
                staged: args.staged,
            }
        }
        TOOL_PROJECT_PROPOSE_PATCH => {
            let args: ProposePatchArgs = serde_json::from_str(&wire.function.arguments)
                .map_err(|_| WorkspaceToolError::InvalidArguments)?;
            validate_relative_components(&args.components, false)?;
            let expected_base_sha256 = parse_sha256_hex(&args.expected_base_sha256)?;
            if args.replacement_text.len() > MAX_PATCH_TEXT_BYTES {
                return Err(WorkspaceToolError::TooLarge);
            }
            if args.replacement_text.contains('\0') {
                return Err(WorkspaceToolError::NonText);
            }
            WorkspaceToolAction::ProposePatch {
                components: args.components,
                expected_base_sha256,
                replacement_text: args.replacement_text,
            }
        }
        _ => return Err(WorkspaceToolError::UnknownTool),
    };

    Ok(ParsedWorkspaceCall {
        id: wire.id,
        action,
        request_sha256: Sha256::digest(bytes).into(),
    })
}

pub fn validate_relative_components(
    components: &[String],
    allow_empty: bool,
) -> Result<(), WorkspaceToolError> {
    if (!allow_empty && components.is_empty()) || components.len() > MAX_PATH_COMPONENTS {
        return Err(WorkspaceToolError::InvalidPath);
    }
    let mut total_bytes = components.len().saturating_sub(1);
    for name in components {
        if !valid_relative_component(name) {
            return Err(WorkspaceToolError::InvalidPath);
        }
        total_bytes = total_bytes
            .checked_add(name.len())
            .ok_or(WorkspaceToolError::InvalidPath)?;
    }
    if total_bytes > MAX_PATH_BYTES {
        return Err(WorkspaceToolError::InvalidPath);
    }
    Ok(())
}

fn valid_relative_component(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || name.trim() != name
        || name.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '/' | '\\'
                        | ':'
                        | '*'
                        | '?'
                        | '<'
                        | '>'
                        | '|'
                        | '"'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}'
                        | '\u{feff}'
                )
        })
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.']);
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    if matches!(
        stem,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "conin$"
            | "conout$"
            | "credentials"
            | "credential"
            | "secrets"
            | "secret"
            | "passwords"
            | "password"
            | "id_rsa"
            | "id_dsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "auth"
            | "token"
            | "tokens"
            | "apikey"
            | "api-key"
            | "api_key"
            | "api_keys"
            | "api-keys"
            | "private_key"
            | "private-key"
            | "service-account"
            | "service_account"
    ) || matches!(ext, "pem" | "key" | "p12" | "pfx" | "kdbx" | "ppk")
    {
        return false;
    }
    if let Some(suffix) = stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"))
        && matches!(
            suffix,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    {
        return false;
    }
    true
}

pub fn parse_sha256_hex(hex: &str) -> Result<[u8; 32], WorkspaceToolError> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WorkspaceToolError::InvalidDigest);
    }
    let mut out = [0u8; 32];
    let raw = hex.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(raw[i * 2]).ok_or(WorkspaceToolError::InvalidDigest)?;
        let lo = hex_nibble(raw[i * 2 + 1]).ok_or(WorkspaceToolError::InvalidDigest)?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Move-only, non-Clone, non-Serialize one-shot approval token for executing
/// one exact parsed workspace tool call under one `(RunKey, project_grant_id)`.
pub struct ApprovalToken {
    broker_identity: Arc<()>,
    token_id: u64,
    run_key: RunKey,
    call_id: String,
    request_sha256: [u8; 32],
    project_grant_id: u64,
    expires_at: Instant,
}

impl ApprovalToken {
    pub fn run_key(&self) -> RunKey {
        self.run_key
    }

    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }

    pub fn project_grant_id(&self) -> u64 {
        self.project_grant_id
    }

    pub fn expires_at(&self) -> Instant {
        self.expires_at
    }
}

impl fmt::Debug for ApprovalToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApprovalToken")
            .field("token_id", &self.token_id)
            .field("run_key", &self.run_key)
            .field("call_id", &self.call_id)
            .field("project_grant_id", &self.project_grant_id)
            .finish()
    }
}

/// Move-only receipt minted solely when `WorkspaceToolBroker::consume_approval`
/// succeeds. Required to record real executor output for disclosure approval.
pub struct ExecutionReceipt {
    broker_identity: Arc<()>,
    run_key: RunKey,
    call_id: String,
    request_sha256: [u8; 32],
    project_grant_id: u64,
}

impl ExecutionReceipt {
    pub fn run_key(&self) -> RunKey {
        self.run_key
    }

    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }

    pub fn project_grant_id(&self) -> u64 {
        self.project_grant_id
    }
}

/// Move-only witness proving executor output was captured from a broker-consumed
/// `ExecutionReceipt` (cannot be forged from frontend-supplied tool results).
pub struct VerifiedToolOutput {
    broker_identity: Arc<()>,
    run_key: RunKey,
    call_id: String,
    request_sha256: [u8; 32],
    project_grant_id: u64,
    output_sha256: [u8; 32],
    bytes_len: usize,
}

impl VerifiedToolOutput {
    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    pub fn output_sha256(&self) -> [u8; 32] {
        self.output_sha256
    }

    pub fn bytes_len(&self) -> usize {
        self.bytes_len
    }
}

/// Separate move-only, non-Clone, non-Serialize one-shot approval token
/// authorizing disclosure of one exact executor output back to the model.
pub struct DisclosureApproval {
    broker_identity: Arc<()>,
    token_id: u64,
    run_key: RunKey,
    call_id: String,
    request_sha256: [u8; 32],
    project_grant_id: u64,
    output_sha256: [u8; 32],
    expires_at: Instant,
}

impl DisclosureApproval {
    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }

    pub fn output_sha256(&self) -> [u8; 32] {
        self.output_sha256
    }

    pub fn expires_at(&self) -> Instant {
        self.expires_at
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisclosedToolResult {
    pub run_key: RunKey,
    pub call_id: String,
    pub project_grant_id: u64,
    pub request_sha256: [u8; 32],
    pub output_sha256: [u8; 32],
    pub output_bytes: Vec<u8>,
}

type CallScopeKey = (u64, u64, u64, u64, String);

fn scope_key(run_key: RunKey, project_grant_id: u64, call_id: &str) -> CallScopeKey {
    (
        run_key.workspace.get(),
        run_key.epoch.get(),
        run_key.run.get(),
        project_grant_id,
        call_id.to_owned(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PermitStatus {
    Issued,
    Consumed,
    Expired,
}

struct StoredApproval {
    run_key: RunKey,
    call_id: String,
    request_sha256: [u8; 32],
    project_grant_id: u64,
    expires_at: Instant,
    status: PermitStatus,
}

struct StoredDisclosure {
    run_key: RunKey,
    call_id: String,
    request_sha256: [u8; 32],
    project_grant_id: u64,
    output_sha256: [u8; 32],
    expires_at: Instant,
    status: PermitStatus,
}

/// In-memory one-shot execution and disclosure broker for workspace tools.
/// Every issued `ApprovalToken` and `DisclosureApproval` is tracked by ID and
/// scoped to `(RunKey, project_grant_id, call_id, request_sha256)` so replays,
/// cross-scope swaps, expiry, and fabricated outputs fail closed.
pub struct WorkspaceToolBroker {
    identity: Arc<()>,
    next_token_id: u64,
    seen_calls: BTreeSet<CallScopeKey>,
    approvals: BTreeMap<u64, StoredApproval>,
    verified_outputs: BTreeMap<CallScopeKey, [u8; 32]>,
    disclosure_seen: BTreeSet<CallScopeKey>,
    disclosures: BTreeMap<u64, StoredDisclosure>,
}

impl Default for WorkspaceToolBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceToolBroker {
    pub fn new() -> Self {
        Self {
            identity: Arc::new(()),
            next_token_id: 1,
            seen_calls: BTreeSet::new(),
            approvals: BTreeMap::new(),
            verified_outputs: BTreeMap::new(),
            disclosure_seen: BTreeSet::new(),
            disclosures: BTreeMap::new(),
        }
    }

    pub fn issue_approval(
        &mut self,
        run_key: RunKey,
        call: &ParsedWorkspaceCall,
        project_grant_id: u64,
        ttl: Duration,
    ) -> Result<ApprovalToken, WorkspaceToolError> {
        self.issue_approval_at(run_key, call, project_grant_id, ttl, Instant::now())
    }

    fn issue_approval_at(
        &mut self,
        run_key: RunKey,
        call: &ParsedWorkspaceCall,
        project_grant_id: u64,
        ttl: Duration,
        now: Instant,
    ) -> Result<ApprovalToken, WorkspaceToolError> {
        if project_grant_id == 0 {
            return Err(WorkspaceToolError::InvalidScope);
        }
        if ttl.is_zero() {
            return Err(WorkspaceToolError::InvalidTtl);
        }
        let expires_at = now.checked_add(ttl).ok_or(WorkspaceToolError::InvalidTtl)?;
        let key = scope_key(run_key, project_grant_id, &call.id);
        if self.seen_calls.contains(&key) {
            return Err(WorkspaceToolError::Replay);
        }
        if self.approvals.len() >= MAX_BROKER_RECORDS {
            return Err(WorkspaceToolError::Capacity);
        }
        let token_id = self.alloc_token_id()?;
        self.seen_calls.insert(key);
        self.approvals.insert(
            token_id,
            StoredApproval {
                run_key,
                call_id: call.id.clone(),
                request_sha256: call.request_sha256,
                project_grant_id,
                expires_at,
                status: PermitStatus::Issued,
            },
        );
        Ok(ApprovalToken {
            broker_identity: Arc::clone(&self.identity),
            token_id,
            run_key,
            call_id: call.id.clone(),
            request_sha256: call.request_sha256,
            project_grant_id,
            expires_at,
        })
    }

    pub fn consume_approval(
        &mut self,
        token: ApprovalToken,
        run_key: RunKey,
        call: &ParsedWorkspaceCall,
        project_grant_id: u64,
    ) -> Result<ExecutionReceipt, WorkspaceToolError> {
        self.consume_approval_at(token, run_key, call, project_grant_id, Instant::now())
    }

    fn consume_approval_at(
        &mut self,
        token: ApprovalToken,
        run_key: RunKey,
        call: &ParsedWorkspaceCall,
        project_grant_id: u64,
        now: Instant,
    ) -> Result<ExecutionReceipt, WorkspaceToolError> {
        if !Arc::ptr_eq(&self.identity, &token.broker_identity) {
            return Err(WorkspaceToolError::Unauthorized);
        }
        if token.run_key != run_key
            || token.call_id != call.id
            || token.request_sha256 != call.request_sha256
            || token.project_grant_id != project_grant_id
        {
            return Err(WorkspaceToolError::ScopeMismatch);
        }
        let stored = self
            .approvals
            .get_mut(&token.token_id)
            .ok_or(WorkspaceToolError::Replay)?;
        if stored.status != PermitStatus::Issued {
            return Err(WorkspaceToolError::Replay);
        }
        if stored.run_key != run_key
            || stored.call_id != call.id
            || stored.request_sha256 != call.request_sha256
            || stored.project_grant_id != project_grant_id
        {
            return Err(WorkspaceToolError::ScopeMismatch);
        }
        if now > stored.expires_at || now > token.expires_at {
            stored.status = PermitStatus::Expired;
            return Err(WorkspaceToolError::Expired);
        }
        stored.status = PermitStatus::Consumed;
        Ok(ExecutionReceipt {
            broker_identity: Arc::clone(&self.identity),
            run_key,
            call_id: call.id.clone(),
            request_sha256: call.request_sha256,
            project_grant_id,
        })
    }

    /// Record real executor output produced immediately after consuming an
    /// `ApprovalToken`. The returned witness is required to mint a
    /// `DisclosureApproval`, preventing frontend-fabricated tool results.
    pub fn record_executor_output(
        &mut self,
        receipt: ExecutionReceipt,
        output_bytes: &[u8],
    ) -> Result<VerifiedToolOutput, WorkspaceToolError> {
        if !Arc::ptr_eq(&self.identity, &receipt.broker_identity) {
            return Err(WorkspaceToolError::Unauthorized);
        }
        if output_bytes.len() > MAX_WORKSPACE_OUTPUT_BYTES {
            return Err(WorkspaceToolError::TooLarge);
        }
        let key = scope_key(receipt.run_key, receipt.project_grant_id, &receipt.call_id);
        if self.verified_outputs.contains_key(&key) {
            return Err(WorkspaceToolError::Replay);
        }
        let output_sha256: [u8; 32] = Sha256::digest(output_bytes).into();
        self.verified_outputs.insert(key, output_sha256);
        Ok(VerifiedToolOutput {
            broker_identity: Arc::clone(&self.identity),
            run_key: receipt.run_key,
            call_id: receipt.call_id,
            request_sha256: receipt.request_sha256,
            project_grant_id: receipt.project_grant_id,
            output_sha256,
            bytes_len: output_bytes.len(),
        })
    }

    pub fn issue_disclosure_approval(
        &mut self,
        verified: &VerifiedToolOutput,
        ttl: Duration,
    ) -> Result<DisclosureApproval, WorkspaceToolError> {
        self.issue_disclosure_approval_at(verified, ttl, Instant::now())
    }

    fn issue_disclosure_approval_at(
        &mut self,
        verified: &VerifiedToolOutput,
        ttl: Duration,
        now: Instant,
    ) -> Result<DisclosureApproval, WorkspaceToolError> {
        if !Arc::ptr_eq(&self.identity, &verified.broker_identity) {
            return Err(WorkspaceToolError::Unauthorized);
        }
        if ttl.is_zero() {
            return Err(WorkspaceToolError::InvalidTtl);
        }
        let expires_at = now.checked_add(ttl).ok_or(WorkspaceToolError::InvalidTtl)?;
        let key = scope_key(
            verified.run_key,
            verified.project_grant_id,
            &verified.call_id,
        );
        let stored_digest = self
            .verified_outputs
            .get(&key)
            .copied()
            .ok_or(WorkspaceToolError::OutputMismatch)?;
        if stored_digest != verified.output_sha256 {
            return Err(WorkspaceToolError::OutputMismatch);
        }
        if self.disclosure_seen.contains(&key) {
            return Err(WorkspaceToolError::Replay);
        }
        if self.disclosures.len() >= MAX_BROKER_RECORDS {
            return Err(WorkspaceToolError::Capacity);
        }
        let token_id = self.alloc_token_id()?;
        self.disclosure_seen.insert(key);
        self.disclosures.insert(
            token_id,
            StoredDisclosure {
                run_key: verified.run_key,
                call_id: verified.call_id.clone(),
                request_sha256: verified.request_sha256,
                project_grant_id: verified.project_grant_id,
                output_sha256: verified.output_sha256,
                expires_at,
                status: PermitStatus::Issued,
            },
        );
        Ok(DisclosureApproval {
            broker_identity: Arc::clone(&self.identity),
            token_id,
            run_key: verified.run_key,
            call_id: verified.call_id.clone(),
            request_sha256: verified.request_sha256,
            project_grant_id: verified.project_grant_id,
            output_sha256: verified.output_sha256,
            expires_at,
        })
    }

    pub fn consume_disclosure(
        &mut self,
        approval: DisclosureApproval,
        run_key: RunKey,
        call_id: &str,
        project_grant_id: u64,
        output_bytes: &[u8],
    ) -> Result<DisclosedToolResult, WorkspaceToolError> {
        self.consume_disclosure_at(
            approval,
            run_key,
            call_id,
            project_grant_id,
            output_bytes,
            Instant::now(),
        )
    }

    fn consume_disclosure_at(
        &mut self,
        approval: DisclosureApproval,
        run_key: RunKey,
        call_id: &str,
        project_grant_id: u64,
        output_bytes: &[u8],
        now: Instant,
    ) -> Result<DisclosedToolResult, WorkspaceToolError> {
        if !Arc::ptr_eq(&self.identity, &approval.broker_identity) {
            return Err(WorkspaceToolError::Unauthorized);
        }
        if approval.run_key != run_key
            || approval.call_id != call_id
            || approval.project_grant_id != project_grant_id
        {
            return Err(WorkspaceToolError::ScopeMismatch);
        }
        let stored = self
            .disclosures
            .get_mut(&approval.token_id)
            .ok_or(WorkspaceToolError::Replay)?;
        if stored.status != PermitStatus::Issued {
            return Err(WorkspaceToolError::Replay);
        }
        if stored.run_key != run_key
            || stored.call_id != call_id
            || stored.project_grant_id != project_grant_id
            || stored.request_sha256 != approval.request_sha256
        {
            return Err(WorkspaceToolError::ScopeMismatch);
        }
        if now > stored.expires_at || now > approval.expires_at {
            stored.status = PermitStatus::Expired;
            return Err(WorkspaceToolError::Expired);
        }
        if output_bytes.len() > MAX_WORKSPACE_OUTPUT_BYTES {
            return Err(WorkspaceToolError::TooLarge);
        }
        let actual_sha256: [u8; 32] = Sha256::digest(output_bytes).into();
        if actual_sha256 != stored.output_sha256 || actual_sha256 != approval.output_sha256 {
            return Err(WorkspaceToolError::OutputMismatch);
        }
        stored.status = PermitStatus::Consumed;
        Ok(DisclosedToolResult {
            run_key,
            call_id: call_id.to_owned(),
            project_grant_id,
            request_sha256: stored.request_sha256,
            output_sha256: actual_sha256,
            output_bytes: output_bytes.to_vec(),
        })
    }

    fn alloc_token_id(&mut self) -> Result<u64, WorkspaceToolError> {
        let id = self.next_token_id;
        self.next_token_id = self
            .next_token_id
            .checked_add(1)
            .ok_or(WorkspaceToolError::Capacity)?;
        Ok(id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchPreview {
    pub path: String,
    pub base_sha256: [u8; 32],
    pub after_sha256: [u8; 32],
    pub unified_diff: String,
    pub changed: bool,
}

/// Verify the current file bytes match `expected_base_sha256` (CAS) and return
/// a deterministic unified diff preview for `replacement_text`.
pub fn verify_base_and_preview_patch(
    path: &str,
    current_bytes: &[u8],
    expected_base_sha256: [u8; 32],
    replacement_text: &str,
) -> Result<PatchPreview, WorkspaceToolError> {
    if current_bytes.len() > MAX_PATCH_TEXT_BYTES || replacement_text.len() > MAX_PATCH_TEXT_BYTES {
        return Err(WorkspaceToolError::TooLarge);
    }
    if current_bytes.contains(&0) || replacement_text.contains('\0') {
        return Err(WorkspaceToolError::NonText);
    }
    let current_text =
        std::str::from_utf8(current_bytes).map_err(|_| WorkspaceToolError::NonText)?;
    let actual_base_sha256: [u8; 32] = Sha256::digest(current_bytes).into();
    if actual_base_sha256 != expected_base_sha256 {
        return Err(WorkspaceToolError::BaseHashMismatch);
    }
    let after_sha256: [u8; 32] = Sha256::digest(replacement_text.as_bytes()).into();
    let unified_diff = unified_diff_preview(path, current_text, replacement_text);
    if unified_diff.len() > MAX_DIFF_BYTES {
        return Err(WorkspaceToolError::TooLarge);
    }
    Ok(PatchPreview {
        path: path.to_owned(),
        base_sha256: actual_base_sha256,
        after_sha256,
        unified_diff,
        changed: actual_base_sha256 != after_sha256,
    })
}

#[derive(Clone, Copy)]
enum DiffOp<'a> {
    Keep(&'a str, bool, bool),
    Remove(&'a str, bool),
    Add(&'a str, bool),
}

fn split_lines_with_trailing_flag(text: &str) -> (Vec<&str>, bool) {
    if text.is_empty() {
        (Vec::new(), true)
    } else if let Some(stripped) = text.strip_suffix('\n') {
        (stripped.split('\n').collect(), true)
    } else {
        (text.split('\n').collect(), false)
    }
}

/// Produce a deterministic standard unified diff preview with 3 lines of context.
/// Returns an empty string when `before == after`.
pub fn unified_diff_preview(path: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let (old_lines, old_has_nl) = split_lines_with_trailing_flag(before);
    let (new_lines, new_has_nl) = split_lines_with_trailing_flag(after);

    let mut prefix = 0;
    let max_prefix = old_lines.len().min(new_lines.len());
    while prefix < max_prefix && old_lines[prefix] == new_lines[prefix] {
        // Do not absorb the final line into the unchanged prefix when newline
        // termination differs between before and after.
        let at_old_end = prefix + 1 == old_lines.len();
        let at_new_end = prefix + 1 == new_lines.len();
        if (at_old_end || at_new_end) && old_has_nl != new_has_nl {
            break;
        }
        prefix += 1;
    }

    let mut suffix = 0;
    if old_has_nl == new_has_nl {
        let max_suffix = old_lines.len().min(new_lines.len()).saturating_sub(prefix);
        while suffix < max_suffix
            && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
        {
            suffix += 1;
        }
    }

    let old_mid_end = old_lines.len() - suffix;
    let new_mid_end = new_lines.len() - suffix;
    let old_mid = &old_lines[prefix..old_mid_end];
    let new_mid = &new_lines[prefix..new_mid_end];

    let mut ops = Vec::with_capacity(old_lines.len() + new_lines.len());
    for (i, line) in old_lines[..prefix].iter().enumerate() {
        let o_nl = i + 1 < old_lines.len() || old_has_nl;
        let n_nl = i + 1 < new_lines.len() || new_has_nl;
        ops.push(DiffOp::Keep(line, o_nl, n_nl));
    }

    let mid_ops = lcs_diff_ops(
        old_mid,
        new_mid,
        prefix,
        old_lines.len(),
        old_has_nl,
        new_lines.len(),
        new_has_nl,
    );
    ops.extend(mid_ops);

    for k in 0..suffix {
        let oi = old_mid_end + k;
        let ni = new_mid_end + k;
        let o_nl = oi + 1 < old_lines.len() || old_has_nl;
        let n_nl = ni + 1 < new_lines.len() || new_has_nl;
        ops.push(DiffOp::Keep(old_lines[oi], o_nl, n_nl));
    }

    const CONTEXT: usize = 3;
    let changed_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| (!matches!(op, DiffOp::Keep(..))).then_some(idx))
        .collect();
    if changed_indices.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    out.push_str("--- a/");
    out.push_str(path);
    out.push('\n');
    out.push_str("+++ b/");
    out.push_str(path);
    out.push('\n');

    let mut h_idx = 0;
    while h_idx < changed_indices.len() {
        let hunk_start = changed_indices[h_idx].saturating_sub(CONTEXT);
        let mut hunk_last_change = changed_indices[h_idx];
        while h_idx + 1 < changed_indices.len()
            && changed_indices[h_idx + 1] <= hunk_last_change + CONTEXT * 2 + 1
        {
            h_idx += 1;
            hunk_last_change = changed_indices[h_idx];
        }
        let hunk_end = (hunk_last_change + CONTEXT + 1).min(ops.len());

        let mut old_before = 0usize;
        let mut new_before = 0usize;
        for op in &ops[..hunk_start] {
            match op {
                DiffOp::Keep(..) => {
                    old_before += 1;
                    new_before += 1;
                }
                DiffOp::Remove(..) => old_before += 1,
                DiffOp::Add(..) => new_before += 1,
            }
        }
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        for op in &ops[hunk_start..hunk_end] {
            match op {
                DiffOp::Keep(..) => {
                    old_count += 1;
                    new_count += 1;
                }
                DiffOp::Remove(..) => old_count += 1,
                DiffOp::Add(..) => new_count += 1,
            }
        }
        let old_start = if old_count == 0 {
            old_before
        } else {
            old_before + 1
        };
        let new_start = if new_count == 0 {
            new_before
        } else {
            new_before + 1
        };

        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for op in &ops[hunk_start..hunk_end] {
            match *op {
                DiffOp::Keep(line, o_nl, n_nl) => {
                    out.push(' ');
                    out.push_str(line);
                    out.push('\n');
                    if !o_nl || !n_nl {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
                DiffOp::Remove(line, nl) => {
                    out.push('-');
                    out.push_str(line);
                    out.push('\n');
                    if !nl {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
                DiffOp::Add(line, nl) => {
                    out.push('+');
                    out.push_str(line);
                    out.push('\n');
                    if !nl {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
            }
        }
        h_idx += 1;
    }

    out
}

fn lcs_diff_ops<'a>(
    old_mid: &[&'a str],
    new_mid: &[&'a str],
    prefix: usize,
    old_total: usize,
    old_has_nl: bool,
    new_total: usize,
    new_has_nl: bool,
) -> Vec<DiffOp<'a>> {
    let m = old_mid.len();
    let n = new_mid.len();
    let old_nl_at = |i: usize| prefix + i + 1 < old_total || old_has_nl;
    let new_nl_at = |j: usize| prefix + j + 1 < new_total || new_has_nl;

    if m == 0 || n == 0 || m.saturating_mul(n) > 262_144 {
        let mut ops = Vec::with_capacity(m + n);
        for (i, line) in old_mid.iter().enumerate() {
            ops.push(DiffOp::Remove(line, old_nl_at(i)));
        }
        for (j, line) in new_mid.iter().enumerate() {
            ops.push(DiffOp::Add(line, new_nl_at(j)));
        }
        return ops;
    }

    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            let nl_match = old_nl_at(i) == new_nl_at(j);
            dp[i * cols + j] = if old_mid[i] == new_mid[j] && nl_match {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    let mut ops = Vec::with_capacity(m + n);
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        let nl_match = old_nl_at(i) == new_nl_at(j);
        if old_mid[i] == new_mid[j] && nl_match {
            ops.push(DiffOp::Keep(old_mid[i], old_nl_at(i), new_nl_at(j)));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            ops.push(DiffOp::Remove(old_mid[i], old_nl_at(i)));
            i += 1;
        } else {
            ops.push(DiffOp::Add(new_mid[j], new_nl_at(j)));
            j += 1;
        }
    }
    while i < m {
        ops.push(DiffOp::Remove(old_mid[i], old_nl_at(i)));
        i += 1;
    }
    while j < n {
        ops.push(DiffOp::Add(new_mid[j], new_nl_at(j)));
        j += 1;
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{RunId, WorkspaceEpoch, WorkspaceId};

    fn run_key(ws: u64, ep: u64, run: u64) -> RunKey {
        RunKey {
            workspace: WorkspaceId::new(ws).unwrap(),
            epoch: WorkspaceEpoch::new(ep).unwrap(),
            run: RunId::new(run).unwrap(),
        }
    }

    fn call_json(id: &str, name: &str, args: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "id": id,
            "type": "function",
            "function": {
                "name": name,
                "arguments": serde_json::to_string(&args).unwrap(),
            }
        }))
        .unwrap()
    }

    #[test]
    fn canonical_descriptors_mark_read_only_and_patch_write() {
        let tools = workspace_tool_descriptors();
        let names: Vec<_> = tools.iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            vec![
                TOOL_PROJECT_LIST,
                TOOL_PROJECT_READ,
                TOOL_PROJECT_SEARCH,
                TOOL_PROJECT_GIT_STATUS,
                TOOL_PROJECT_GIT_DIFF,
                TOOL_PROJECT_PROPOSE_PATCH,
            ]
        );
        for desc in tools {
            let expected_ro = desc.name != TOOL_PROJECT_PROPOSE_PATCH;
            assert_eq!(desc.read_only, expected_ro);
            assert!(!desc.input_schema.is_empty());
        }
    }

    #[test]
    fn parses_valid_calls_and_rejects_unknown_fields_and_traversal() {
        let list_call = parse_workspace_tool_call(&call_json(
            "call_1",
            TOOL_PROJECT_LIST,
            serde_json::json!({ "components": ["src"] }),
        ))
        .unwrap();
        assert_eq!(list_call.tool_name(), TOOL_PROJECT_LIST);
        assert!(list_call.is_read_only());

        let read_call = parse_workspace_tool_call(&call_json(
            "call_2",
            TOOL_PROJECT_READ,
            serde_json::json!({ "components": ["src", "lib.rs"], "max_bytes": 1024 }),
        ))
        .unwrap();
        assert_eq!(
            read_call.action(),
            &WorkspaceToolAction::Read {
                components: vec!["src".into(), "lib.rs".into()],
                max_bytes: 1024,
            }
        );

        let search_call = parse_workspace_tool_call(&call_json(
            "call_3",
            TOOL_PROJECT_SEARCH,
            serde_json::json!({
                "root_components": ["src"],
                "pattern": "TODO",
                "case_sensitive": true,
                "max_matches": 20,
                "max_depth": 3
            }),
        ))
        .unwrap();
        assert_eq!(search_call.tool_name(), TOOL_PROJECT_SEARCH);

        assert!(
            parse_workspace_tool_call(&call_json(
                "call_4",
                TOOL_PROJECT_GIT_STATUS,
                serde_json::json!({})
            ))
            .is_ok()
        );
        assert!(
            parse_workspace_tool_call(&call_json(
                "call_5",
                TOOL_PROJECT_GIT_DIFF,
                serde_json::json!({ "components": ["src"], "staged": true })
            ))
            .is_ok()
        );

        let base_hex = sha256_hex(b"old\n");
        let patch_call = parse_workspace_tool_call(&call_json(
            "call_6",
            TOOL_PROJECT_PROPOSE_PATCH,
            serde_json::json!({
                "components": ["src", "main.rs"],
                "expected_base_sha256": base_hex,
                "replacement_text": "new\n"
            }),
        ))
        .unwrap();
        assert!(!patch_call.is_read_only());

        // Unknown field inside envelope
        let bad_envelope = serde_json::to_vec(&serde_json::json!({
            "id": "call_x",
            "type": "function",
            "extra": true,
            "function": { "name": TOOL_PROJECT_GIT_STATUS, "arguments": "{}" }
        }))
        .unwrap();
        assert_eq!(
            parse_workspace_tool_call(&bad_envelope),
            Err(WorkspaceToolError::InvalidCall)
        );

        // Unknown field inside arguments
        assert_eq!(
            parse_workspace_tool_call(&call_json(
                "call_bad",
                TOOL_PROJECT_GIT_STATUS,
                serde_json::json!({ "unexpected": 1 })
            )),
            Err(WorkspaceToolError::InvalidArguments)
        );

        // Unknown tool
        assert_eq!(
            parse_workspace_tool_call(&call_json("call_u", "shell_exec", serde_json::json!({}))),
            Err(WorkspaceToolError::UnknownTool)
        );

        // Path traversal / unsafe components
        for bad_comp in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "bad\0name",
            "line\nbreak",
            ".env",
            "CON",
        ] {
            assert_eq!(
                parse_workspace_tool_call(&call_json(
                    "call_p",
                    TOOL_PROJECT_READ,
                    serde_json::json!({ "components": [bad_comp] })
                )),
                Err(WorkspaceToolError::InvalidPath)
            );
        }

        // Empty path for read/patch refused
        assert_eq!(
            parse_workspace_tool_call(&call_json(
                "call_empty",
                TOOL_PROJECT_READ,
                serde_json::json!({ "components": [] })
            )),
            Err(WorkspaceToolError::InvalidPath)
        );

        // Malformed SHA-256 hex digest refused
        for bad_hex in [
            "",
            "abcd",
            &format!("0x{}", "a".repeat(62)),
            &"z".repeat(64),
        ] {
            assert_eq!(
                parse_workspace_tool_call(&call_json(
                    "call_h",
                    TOOL_PROJECT_PROPOSE_PATCH,
                    serde_json::json!({
                        "components": ["a.txt"],
                        "expected_base_sha256": bad_hex,
                        "replacement_text": "hi"
                    })
                )),
                Err(WorkspaceToolError::InvalidDigest)
            );
        }

        // Oversized query and out-of-range bounds refused
        assert_eq!(
            parse_workspace_tool_call(&call_json(
                "call_q",
                TOOL_PROJECT_SEARCH,
                serde_json::json!({ "pattern": "a".repeat(MAX_SEARCH_QUERY_BYTES + 1) })
            )),
            Err(WorkspaceToolError::InvalidArguments)
        );
        assert_eq!(
            parse_workspace_tool_call(&call_json(
                "call_m",
                TOOL_PROJECT_SEARCH,
                serde_json::json!({ "pattern": "ok", "max_matches": 0 })
            )),
            Err(WorkspaceToolError::InvalidArguments)
        );
        assert_eq!(
            parse_workspace_tool_call(&call_json(
                "call_d",
                TOOL_PROJECT_SEARCH,
                serde_json::json!({ "pattern": "ok", "max_depth": MAX_SEARCH_DEPTH + 1 })
            )),
            Err(WorkspaceToolError::InvalidArguments)
        );
    }

    #[test]
    fn one_shot_approval_replay_expiry_and_disclosure_binding() {
        let mut broker = WorkspaceToolBroker::new();
        let mut other_broker = WorkspaceToolBroker::new();
        let key = run_key(1, 2, 3);
        let other_key = run_key(1, 2, 4);
        let call = parse_workspace_tool_call(&call_json(
            "call_exec",
            TOOL_PROJECT_READ,
            serde_json::json!({ "components": ["README.md"] }),
        ))
        .unwrap();
        let altered_call = parse_workspace_tool_call(&call_json(
            "call_exec",
            TOOL_PROJECT_READ,
            serde_json::json!({ "components": ["OTHER.md"] }),
        ))
        .unwrap();

        let t0 = Instant::now();
        let token = broker
            .issue_approval_at(key, &call, 42, Duration::from_secs(10), t0)
            .unwrap();

        // Cannot re-issue for the same (RunKey, project_grant_id, call_id)
        assert_eq!(
            broker
                .issue_approval_at(key, &call, 42, Duration::from_secs(10), t0)
                .unwrap_err(),
            WorkspaceToolError::Replay
        );

        // Wrong broker refused
        let foreign_token = other_broker
            .issue_approval_at(key, &call, 42, Duration::from_secs(10), t0)
            .unwrap();
        assert_eq!(
            broker
                .consume_approval_at(foreign_token, key, &call, 42, t0)
                .err(),
            Some(WorkspaceToolError::Unauthorized)
        );

        // Wrong run_key, grant_id, or altered request bytes refused
        assert_eq!(
            broker
                .consume_approval_at(
                    ApprovalToken {
                        broker_identity: Arc::clone(&broker.identity),
                        token_id: token.token_id,
                        run_key: token.run_key,
                        call_id: token.call_id.clone(),
                        request_sha256: token.request_sha256,
                        project_grant_id: token.project_grant_id,
                        expires_at: token.expires_at,
                    },
                    other_key,
                    &call,
                    42,
                    t0
                )
                .err(),
            Some(WorkspaceToolError::ScopeMismatch)
        );
        assert_eq!(
            broker
                .consume_approval_at(
                    ApprovalToken {
                        broker_identity: Arc::clone(&broker.identity),
                        token_id: token.token_id,
                        run_key: token.run_key,
                        call_id: token.call_id.clone(),
                        request_sha256: token.request_sha256,
                        project_grant_id: token.project_grant_id,
                        expires_at: token.expires_at,
                    },
                    key,
                    &altered_call,
                    42,
                    t0
                )
                .err(),
            Some(WorkspaceToolError::ScopeMismatch)
        );

        // Consuming once succeeds; replaying fails
        let receipt = broker
            .consume_approval_at(
                ApprovalToken {
                    broker_identity: Arc::clone(&broker.identity),
                    token_id: token.token_id,
                    run_key: token.run_key,
                    call_id: token.call_id.clone(),
                    request_sha256: token.request_sha256,
                    project_grant_id: token.project_grant_id,
                    expires_at: token.expires_at,
                },
                key,
                &call,
                42,
                t0 + Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(
            broker
                .consume_approval_at(token, key, &call, 42, t0 + Duration::from_secs(5))
                .err(),
            Some(WorkspaceToolError::Replay)
        );

        // Expiry refusal
        let call2 = parse_workspace_tool_call(&call_json(
            "call_exp",
            TOOL_PROJECT_LIST,
            serde_json::json!({}),
        ))
        .unwrap();
        let exp_token = broker
            .issue_approval_at(key, &call2, 42, Duration::from_secs(5), t0)
            .unwrap();
        assert_eq!(
            broker
                .consume_approval_at(exp_token, key, &call2, 42, t0 + Duration::from_secs(6))
                .err(),
            Some(WorkspaceToolError::Expired)
        );

        // Separate DisclosureApproval bound to real executor output bytes
        let real_output = br#"{"text":"hello from disk"}"#;
        let fake_output = br#"{"text":"fabricated by frontend"}"#;
        let verified = broker.record_executor_output(receipt, real_output).unwrap();
        let disc = broker
            .issue_disclosure_approval_at(&verified, Duration::from_secs(10), t0)
            .unwrap();
        assert_eq!(
            broker
                .consume_disclosure_at(
                    DisclosureApproval {
                        broker_identity: Arc::clone(&broker.identity),
                        token_id: disc.token_id,
                        run_key: disc.run_key,
                        call_id: disc.call_id.clone(),
                        request_sha256: disc.request_sha256,
                        project_grant_id: disc.project_grant_id,
                        output_sha256: disc.output_sha256,
                        expires_at: disc.expires_at,
                    },
                    key,
                    "call_exec",
                    42,
                    fake_output,
                    t0,
                )
                .err(),
            Some(WorkspaceToolError::OutputMismatch)
        );
        let disclosed = broker
            .consume_disclosure_at(
                DisclosureApproval {
                    broker_identity: Arc::clone(&broker.identity),
                    token_id: disc.token_id,
                    run_key: disc.run_key,
                    call_id: disc.call_id.clone(),
                    request_sha256: disc.request_sha256,
                    project_grant_id: disc.project_grant_id,
                    output_sha256: disc.output_sha256,
                    expires_at: disc.expires_at,
                },
                key,
                "call_exec",
                42,
                real_output,
                t0 + Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(disclosed.output_bytes, real_output);
        assert_eq!(
            broker
                .consume_disclosure_at(disc, key, "call_exec", 42, real_output, t0)
                .err(),
            Some(WorkspaceToolError::Replay)
        );
    }

    #[test]
    fn cas_patch_preview_and_exact_unified_diff() {
        let before = "line1\nline2\nold_line\nline4\nline5\n";
        let after = "line1\nline2\nnew_line\nline4\nline5\n";
        let base_sha = parse_sha256_hex(&sha256_hex(before.as_bytes())).unwrap();
        let stale_sha = parse_sha256_hex(&sha256_hex(b"different content\n")).unwrap();

        assert_eq!(
            verify_base_and_preview_patch("src/lib.rs", before.as_bytes(), stale_sha, after),
            Err(WorkspaceToolError::BaseHashMismatch)
        );

        let preview =
            verify_base_and_preview_patch("src/lib.rs", before.as_bytes(), base_sha, after)
                .unwrap();
        assert!(preview.changed);
        assert_eq!(preview.base_sha256, base_sha);
        assert_eq!(
            preview.unified_diff,
            concat!(
                "--- a/src/lib.rs\n",
                "+++ b/src/lib.rs\n",
                "@@ -1,5 +1,5 @@\n",
                " line1\n",
                " line2\n",
                "-old_line\n",
                "+new_line\n",
                " line4\n",
                " line5\n",
            )
        );

        // No-op patch
        let noop = verify_base_and_preview_patch("src/lib.rs", before.as_bytes(), base_sha, before)
            .unwrap();
        assert!(!noop.changed);
        assert!(noop.unified_diff.is_empty());

        // Trailing newline change
        assert_eq!(
            unified_diff_preview("a.txt", "hello", "hello\n"),
            concat!(
                "--- a/a.txt\n",
                "+++ b/a.txt\n",
                "@@ -1,1 +1,1 @@\n",
                "-hello\n",
                "\\ No newline at end of file\n",
                "+hello\n",
            )
        );

        // Binary / NUL refused
        assert_eq!(
            verify_base_and_preview_patch("bin.dat", b"abc\0def", base_sha, "xyz"),
            Err(WorkspaceToolError::NonText)
        );
    }
}
