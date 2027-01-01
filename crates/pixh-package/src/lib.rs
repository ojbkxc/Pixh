//! Shared, side-effect-free manifest and byte verification, not an installer.
//! A plan is not an authorization to install; a native adapter must authenticate
//! the manifest, safely open files without following links, and durably journal
//! platform-specific activation. No operation here mutates an installation.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read};

const IDENTITY: &str = include_str!("../../../release/identity.json");
const MAX_FILES: usize = 60_000;
const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidIdentity,
    InvalidManifest,
    WrongRelease,
    WrongTarget,
    InvalidPath,
    CollidingPath,
    InvalidHash,
    Limit,
    SizeMismatch,
    DigestMismatch,
    ReadFailure,
    InvalidTransaction,
}

#[derive(Deserialize)]
struct Identity {
    product: String,
    repository: String,
    version: String,
    targets: Vec<String>,
    #[serde(rename = "artifactExtensions")]
    artifact_extensions: BTreeMap<String, String>,
}

fn identity(expected_target: &str) -> Result<Identity, Error> {
    let id: Identity = serde_json::from_str(IDENTITY).map_err(|_| Error::InvalidIdentity)?;
    if id.product != "Pixh"
        || id.repository != "ojbkxc/Pixh"
        || id.version != env!("CARGO_PKG_VERSION")
        || parse_version(&id.version).is_none()
    {
        return Err(Error::InvalidIdentity);
    }
    if id.targets.len() != id.artifact_extensions.len()
        || id.targets.iter().any(|target| !match id
            .artifact_extensions
            .get(target)
            .map(String::as_str)
        {
            Some("exe" | "msi") => target.starts_with("windows-"),
            Some("deb") => target.starts_with("linux-"),
            Some("dmg") => target.starts_with("macos-"),
            _ => false,
        })
    {
        return Err(Error::InvalidIdentity);
    }
    if !id.targets.iter().any(|t| t == expected_target) {
        return Err(Error::WrongTarget);
    }
    Ok(id)
}

fn parse_version(s: &str) -> Option<[u16; 3]> {
    let mut out = [0; 3];
    let mut parts = s.split('.');
    for part in &mut out {
        let n = parts.next()?;
        if n.is_empty()
            || (n.len() > 1 && n.starts_with('0'))
            || !n.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        *part = n.parse().ok()?;
    }
    (parts.next().is_none() && out != [0; 3]).then_some(out)
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// Both wire formats preserve schema, release, then target error priority.
fn check_header(schema: bool, release: bool, target: bool) -> Result<(), Error> {
    match (schema, release, target) {
        (false, _, _) => Err(Error::InvalidManifest),
        (_, false, _) => Err(Error::WrongRelease),
        (_, _, false) => Err(Error::WrongTarget),
        _ => Ok(()),
    }
}

// A deliberately conservative common filename alphabet. No platform adapter
// can accept an alias that another platform would treat as a different file.
fn path_components(path: &str) -> Result<Vec<&str>, Error> {
    if path.is_empty() || path.len() > 240 {
        return Err(Error::InvalidPath);
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() > 24 {
        return Err(Error::Limit);
    }
    for part in &parts {
        if part.is_empty()
            || *part == "."
            || *part == ".."
            || part.ends_with('.')
            || part.len() > 128
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(Error::InvalidPath);
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return Err(Error::InvalidPath);
        }
    }
    Ok(parts)
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEntry {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    version: String,
    target: String,
    source_commit: String,
    files: Vec<FileEntry>,
}

/// Shape- and identity-validated, but NOT signature-verified.
#[derive(Debug)]
pub struct CheckedManifest {
    version: String,
    target: String,
    source_commit: String,
    files: Vec<FileEntry>,
}
impl CheckedManifest {
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn target(&self) -> &str {
        &self.target
    }
    pub fn source_commit(&self) -> &str {
        &self.source_commit
    }
    pub fn files(&self) -> &[FileEntry] {
        &self.files
    }
}

pub fn check_manifest(
    json: &[u8],
    expected_target: &str,
    expected_source: &str,
) -> Result<CheckedManifest, Error> {
    let id = identity(expected_target)?;
    if json.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Limit);
    }
    let m: Manifest = serde_json::from_slice(json).map_err(|_| Error::InvalidManifest)?;
    check_header(
        m.schema_version == 1 && hex(expected_source, 40),
        m.version == id.version && m.source_commit == expected_source,
        m.target == expected_target,
    )?;
    if m.files.is_empty() || m.files.len() > MAX_FILES {
        return Err(Error::Limit);
    }
    let mut paths = BTreeMap::<String, (String, bool)>::new();
    let mut total = 0_u64;
    for f in &m.files {
        if !hex(&f.sha256, 64) {
            return Err(Error::InvalidHash);
        }
        total = total
            .checked_add(f.bytes)
            .filter(|v| *v <= MAX_BYTES)
            .ok_or(Error::Limit)?;
        let parts = path_components(&f.path)?;
        let mut prefix = String::new();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                prefix.push('/');
            }
            prefix.push_str(part);
            let file = index + 1 == parts.len();
            if paths.len() >= 120_000 && !paths.contains_key(&prefix.to_ascii_lowercase()) {
                return Err(Error::Limit);
            }
            match paths.entry(prefix.to_ascii_lowercase()) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert((prefix.clone(), file));
                }
                std::collections::btree_map::Entry::Occupied(slot) => {
                    let (existing, existing_file) = slot.get();
                    if *existing != prefix || file || *existing_file {
                        return Err(Error::CollidingPath);
                    }
                }
            }
        }
    }
    Ok(CheckedManifest {
        version: m.version,
        target: m.target,
        source_commit: m.source_commit,
        files: m.files,
    })
}

/// Verify an already opened stream, without loading the whole file. The
/// adapter is responsible for opening the exact manifest path under custody.
pub fn verify_file(entry: &FileEntry, mut data: impl Read) -> Result<(), Error> {
    if entry.bytes > MAX_BYTES {
        return Err(Error::Limit);
    }
    if !hex(&entry.sha256, 64) {
        return Err(Error::InvalidHash);
    }
    let mut hash = Sha256::new();
    let mut remaining = entry.bytes;
    let mut buffer = [0_u8; 64 * 1024];
    while remaining != 0 {
        let limit = remaining.min(buffer.len() as u64) as usize;
        let n = data
            .read(&mut buffer[..limit])
            .map_err(|_| Error::ReadFailure)?;
        if n == 0 {
            return Err(Error::SizeMismatch);
        }
        // Read implementations may violate their documented contract.
        if n > limit {
            return Err(Error::ReadFailure);
        }
        hash.update(&buffer[..n]);
        remaining -= n as u64;
    }
    if data
        .read(&mut buffer[..1])
        .map_err(|_| Error::ReadFailure)?
        != 0
    {
        return Err(Error::SizeMismatch);
    }
    if format!("{:x}", hash.finalize()) != entry.sha256 {
        return Err(Error::DigestMismatch);
    }
    Ok(())
}

/// Prior installation metadata is supplied by a native adapter; this type
/// does not establish that the old installation is authentic or available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed<'a> {
    pub version: &'a str,
    pub target: &'a str,
    pub source_commit: &'a str,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    AuthenticateCandidate,
    AcquireExclusiveLease,
    StageWithoutFollowingLinks,
    VerifyEveryFileAndInventory,
    PersistIntentAndPreviousIdentity,
    ActivateAtomically,
    VerifyHealth,
    CommitJournal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    RestorePrevious,
    RemoveNew,
}
#[derive(Debug, PartialEq, Eq)]
pub struct TransactionPlan {
    pub steps: Vec<Step>,
    // Only apply after confirmed activation and definite health failure.
    // An uncertain activation or commit requires journal reconciliation;
    // never blindly run the recovery action or retry the transaction.
    pub on_confirmed_activation_failure: Recovery,
}

/// The returned ordering is a dry-run contract, not an execution capability.
/// Signature verification remains mandatory before any write/activation.
pub fn plan(
    candidate: &CheckedManifest,
    previous: Option<&Installed<'_>>,
) -> Result<TransactionPlan, Error> {
    let failure = if let Some(old) = previous {
        let old_version = parse_version(old.version).ok_or(Error::InvalidTransaction)?;
        let new_version = parse_version(candidate.version()).ok_or(Error::InvalidTransaction)?;
        if old.target != candidate.target()
            || !hex(old.source_commit, 40)
            || old_version >= new_version
        {
            return Err(Error::InvalidTransaction);
        }
        Recovery::RestorePrevious
    } else {
        Recovery::RemoveNew
    };
    Ok(TransactionPlan {
        steps: vec![
            Step::AuthenticateCandidate,
            Step::AcquireExclusiveLease,
            Step::StageWithoutFollowingLinks,
            Step::VerifyEveryFileAndInventory,
            Step::PersistIntentAndPreviousIdentity,
            Step::ActivateAtomically,
            Step::VerifyHealth,
            Step::CommitJournal,
        ],
        on_confirmed_activation_failure: failure,
    })
}
/// Same wire schema as release/validate.mjs; JS checks shape only. This
/// Rust path additionally verifies the entire actual artifact byte stream.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CandidateRecord {
    schema_version: u32,
    version: String,
    tag: String,
    source_commit: String,
    target: String,
    asset: String,
    bytes: u64,
    sha256: String,
}

/// A byte-match receipt, not an architecture inspection, signature, install,
/// or authorization. A caller still needs trusted same-run provenance plus
/// actual archive and native executable inspection.
#[derive(Debug)]
pub struct ByteVerifiedCandidate {
    record: CandidateRecord,
}
impl ByteVerifiedCandidate {
    pub fn source_commit(&self) -> &str {
        &self.record.source_commit
    }
    pub fn version(&self) -> &str {
        &self.record.version
    }
    pub fn target(&self) -> &str {
        &self.record.target
    }
    pub fn asset(&self) -> &str {
        &self.record.asset
    }
    pub fn bytes(&self) -> u64 {
        self.record.bytes
    }
    pub fn sha256(&self) -> &str {
        &self.record.sha256
    }
}

/// Expected target and source must come independently from the verified
/// build job, not from the record itself. The supplied stream must already
/// be opened under the caller's file custody. No file path is opened here.
pub fn verify_candidate_artifact(
    record_json: &[u8],
    expected_target: &str,
    expected_source: &str,
    stream: impl Read,
) -> Result<ByteVerifiedCandidate, Error> {
    let id = identity(expected_target)?;
    if record_json.len() > 4096 {
        return Err(Error::Limit);
    }
    let record: CandidateRecord =
        serde_json::from_slice(record_json).map_err(|_| Error::InvalidManifest)?;
    check_header(
        record.schema_version == 1 && hex(expected_source, 40),
        record.version == id.version
            && record.tag.strip_prefix('v') == Some(id.version.as_str())
            && record.source_commit == expected_source,
        record.target == expected_target,
    )?;
    let extension = id
        .artifact_extensions
        .get(expected_target)
        .ok_or(Error::WrongTarget)?;
    if record.asset != format!("Pixh-{}-{}.{}", id.version, expected_target, extension) {
        return Err(Error::InvalidPath);
    }
    if record.bytes == 0 {
        return Err(Error::SizeMismatch);
    }
    // Reuse the payload verifier instead of a second hash or length policy.
    verify_file(
        &FileEntry {
            path: record.asset.clone(),
            bytes: record.bytes,
            sha256: record.sha256.clone(),
        },
        stream,
    )?;
    Ok(ByteVerifiedCandidate { record })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn file(path: &str) -> Value {
        json!({"path":path,"bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"})
    }
    fn manifest(files: Vec<Value>) -> Value {
        json!({"schemaVersion":1,"version":env!("CARGO_PKG_VERSION"),"target":"windows-x64","sourceCommit":"a".repeat(40),"files":files})
    }
    fn check(v: Value) -> Result<CheckedManifest, Error> {
        check_manifest(
            &serde_json::to_vec(&v).unwrap(),
            "windows-x64",
            &"a".repeat(40),
        )
    }

    #[test]
    fn artifact_record_hashes_real_bytes_and_binds_job_source_and_target() {
        let source = "a".repeat(40);
        let mut record = json!({
            "schemaVersion":1,"version":env!("CARGO_PKG_VERSION"),
            "tag":format!("v{}",env!("CARGO_PKG_VERSION")),"sourceCommit":source,
            "target":"windows-x64","asset":format!("Pixh-{}-windows-x64.exe",env!("CARGO_PKG_VERSION")),
            "bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        });
        let verify = |r: &Value, bytes: &[u8], target: &str, rev: &str| {
            verify_candidate_artifact(&serde_json::to_vec(r).unwrap(), target, rev, bytes)
        };
        let good = verify(&record, b"abc", "windows-x64", &source).unwrap();
        assert_eq!(good.bytes(), 3);
        assert_eq!(good.source_commit(), source);
        assert_eq!(good.target(), "windows-x64");
        assert_eq!(
            verify(&record, b"abd", "windows-x64", &source).unwrap_err(),
            Error::DigestMismatch
        );
        assert_eq!(
            verify(&record, b"ab", "windows-x64", &source).unwrap_err(),
            Error::SizeMismatch
        );
        assert_eq!(
            verify(&record, b"abcd", "windows-x64", &source).unwrap_err(),
            Error::SizeMismatch
        );
        assert_eq!(
            verify(&record, b"abc", "linux-x64", &source).unwrap_err(),
            Error::WrongTarget
        );
        assert_eq!(
            verify(&record, b"abc", "windows-x64", &"b".repeat(40)).unwrap_err(),
            Error::WrongRelease
        );
        record["asset"] = json!(format!(
            "../Pixh-{}-windows-x64.exe",
            env!("CARGO_PKG_VERSION")
        ));
        assert_eq!(
            verify(&record, b"abc", "windows-x64", &source).unwrap_err(),
            Error::InvalidPath
        );
        record["signed"] = json!(true);
        assert_eq!(
            verify(&record, b"abc", "windows-x64", &source).unwrap_err(),
            Error::InvalidManifest
        );
    }

    #[test]
    fn release_header_priority_is_identical_for_all_targets() {
        let source = "a".repeat(40);
        let id = identity("windows-x64").unwrap();
        for target in &id.targets {
            let mut payload = manifest(vec![file("native")]);
            payload["target"] = json!(target);
            let record = json!({
                "schemaVersion": 1, "version": id.version, "tag": format!("v{}", id.version),
                "sourceCommit": source, "target": target,
                "asset": format!("Pixh-{}-{}.{}", id.version, target, id.artifact_extensions[target]),
                "bytes": 3, "sha256": file("native")["sha256"]
            });
            assert!(
                check_manifest(&serde_json::to_vec(&payload).unwrap(), target, &source).is_ok()
            );
            assert!(
                verify_candidate_artifact(
                    &serde_json::to_vec(&record).unwrap(),
                    target,
                    &source,
                    &b"abc"[..]
                )
                .is_ok()
            );
            // Combined failures prove the original error precedence:
            // malformed schema/expected source > wrong release > wrong target.
            let other = if target == "windows-x64" {
                "linux-x64"
            } else {
                "windows-x64"
            };
            let cases = [
                (
                    json!({"schemaVersion":2,"version":"bad","target":other}),
                    source.as_str(),
                    Error::InvalidManifest,
                ),
                (
                    json!({"version":"bad","target":other}),
                    "bad-source",
                    Error::InvalidManifest,
                ),
                (
                    json!({"version":"bad","target":other}),
                    source.as_str(),
                    Error::WrongRelease,
                ),
                (
                    json!({"sourceCommit":"bad","target":other}),
                    source.as_str(),
                    Error::WrongRelease,
                ),
                (json!({"target":other}), source.as_str(), Error::WrongTarget),
                (
                    json!({"extra":true,"version":"bad","target":other}),
                    source.as_str(),
                    Error::InvalidManifest,
                ),
            ];
            for (changes, expected_source, error) in cases {
                let mut m = payload.clone();
                let mut r = record.clone();
                for (key, value) in changes.as_object().unwrap() {
                    m[key] = value.clone();
                    r[key] = value.clone();
                }
                assert_eq!(
                    check_manifest(&serde_json::to_vec(&m).unwrap(), target, expected_source)
                        .unwrap_err(),
                    error
                );
                assert_eq!(
                    verify_candidate_artifact(
                        &serde_json::to_vec(&r).unwrap(),
                        target,
                        expected_source,
                        &b"abc"[..]
                    )
                    .unwrap_err(),
                    error
                );
            }
            // Artifact-specific tag remains an exact release check before
            // target and asset checks; neither a prefix nor suffix is accepted.
            for tag in [
                id.version.clone(),
                format!("vv{}", id.version),
                format!("v{}0", id.version),
                format!("v{} ", id.version),
            ] {
                let mut wrong = record.clone();
                wrong["tag"] = json!(tag);
                wrong["target"] = json!(other);
                wrong["asset"] = json!("bad");
                assert_eq!(
                    verify_candidate_artifact(
                        &serde_json::to_vec(&wrong).unwrap(),
                        target,
                        &source,
                        &b"abc"[..]
                    )
                    .unwrap_err(),
                    Error::WrongRelease
                );
                wrong["schemaVersion"] = json!(2);
                assert_eq!(
                    verify_candidate_artifact(
                        &serde_json::to_vec(&wrong).unwrap(),
                        target,
                        &source,
                        &b"abc"[..]
                    )
                    .unwrap_err(),
                    Error::InvalidManifest
                );
            }
        }
        // Unsupported requested target precedes size, parsing and source
        // validity; supported targets still reject oversize before parsing.
        let oversized = vec![0; MAX_MANIFEST_BYTES + 1];
        assert_eq!(
            check_manifest(&oversized, "invalid-target", "").unwrap_err(),
            Error::WrongTarget
        );
        assert_eq!(
            check_manifest(&oversized, "windows-x64", "").unwrap_err(),
            Error::Limit
        );
        let oversized_record = &oversized[..4097];
        assert_eq!(
            verify_candidate_artifact(oversized_record, "invalid-target", "", &b""[..])
                .unwrap_err(),
            Error::WrongTarget
        );
        assert_eq!(
            verify_candidate_artifact(oversized_record, "windows-x64", "", &b""[..]).unwrap_err(),
            Error::Limit
        );
    }

    #[test]
    fn exact_release_and_target() {
        let mut v = manifest(vec![file("resources/app.js")]);
        let m = check(v.clone()).unwrap();
        assert_eq!(m.version(), env!("CARGO_PKG_VERSION"));
        v["target"] = json!("macos-arm64");
        assert_eq!(check(v.clone()).unwrap_err(), Error::WrongTarget);
        v["target"] = json!("windows-x64");
        v["version"] = json!("1.0.0");
        assert_eq!(check(v).unwrap_err(), Error::WrongRelease);
        assert_eq!(
            check_manifest(b"{}", "windows-arm64", &"a".repeat(40)).unwrap_err(),
            Error::WrongTarget
        );
    }
    #[test]
    fn rejects_aliases_and_collisions() {
        for path in [
            "../x", "/x", "C:/x", "a\\b", "a:b", "a//b", "a/.", "a/..", "a ", "a.", "CON.txt",
            "Lpt1", "a/nuL", "résumé",
        ] {
            assert_eq!(
                check(manifest(vec![file(path)])).unwrap_err(),
                Error::InvalidPath,
                "{path}"
            );
        }
        for paths in [
            ["a", "a"],
            ["A", "a"],
            ["a", "a/b"],
            ["a/b", "a"],
            ["Dir/a", "dir/b"],
        ] {
            assert_eq!(
                check(manifest(paths.iter().map(|p| file(p)).collect())).unwrap_err(),
                Error::CollidingPath
            );
        }
        assert!(check(manifest(vec![file("Dir/a"), file("Dir/b")])).is_ok());
    }
    #[test]
    fn strict_bytes() {
        let m = check(manifest(vec![file("x")])).unwrap();
        let f = &m.files()[0];
        assert_eq!(verify_file(f, &b"abc"[..]), Ok(()));
        assert_eq!(verify_file(f, &b"ab"[..]), Err(Error::SizeMismatch));
        assert_eq!(verify_file(f, &b"abcd"[..]), Err(Error::SizeMismatch));
        assert_eq!(verify_file(f, &b"abd"[..]), Err(Error::DigestMismatch));
    }
    #[test]
    fn limits_and_no_false_claims() {
        let mut f = file("x");
        f["bytes"] = json!(MAX_BYTES + 1);
        assert_eq!(check(manifest(vec![f])).unwrap_err(), Error::Limit);
        let mut v = manifest(vec![file("x")]);
        v["signed"] = json!(true);
        assert_eq!(check(v).unwrap_err(), Error::InvalidManifest);
    }
    #[test]
    fn plan_preserves_previous_and_never_downgrades() {
        let m = check(manifest(vec![file("x")])).unwrap();
        let fresh = plan(&m, None).unwrap();
        assert_eq!(fresh.steps[0], Step::AuthenticateCandidate);
        assert_eq!(fresh.on_confirmed_activation_failure, Recovery::RemoveNew);
        let old = Installed {
            version: "1.0.0",
            target: "windows-x64",
            source_commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        };
        assert_eq!(
            plan(&m, Some(&old))
                .unwrap()
                .on_confirmed_activation_failure,
            Recovery::RestorePrevious
        );
        let newer = Installed {
            version: "65535.65535.65535",
            ..old.clone()
        };
        assert_eq!(plan(&m, Some(&newer)), Err(Error::InvalidTransaction));
        let wrong = Installed {
            target: "linux-x64",
            ..old
        };
        assert_eq!(plan(&m, Some(&wrong)), Err(Error::InvalidTransaction));
    }
}
