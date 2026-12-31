# Pixh release identity
The single version source is release/identity.json; the first selected release is v1.0.1. The public repository is ojbkxc/Pixh. Every build must derive its version, binary/product identity and release tag from this source, never another repository's version or feed. No installer, updater endpoint, public signing key or private signing configuration is enabled by this document.

## Runtime identity boundary
- Product/display name: Pixh. Native executable: pixh (pixh.exe on Windows); app/bundle ID: com.ojbkxc.pixh.
- Windows: the installer uses the per-user LocalAppData/Pixh product path; application data instead resolves to LocalAppData/com.ojbkxc.pixh/profile-v1 through the stable Tauri bundle identifier.
- macOS: application data resolves to the OS user Application Support/com.ojbkxc.pixh/profile-v1. Do not use another edition's bundle ID or import its data implicitly.
- Linux: application data resolves to XDG_DATA_HOME/com.ojbkxc.pixh/profile-v1 (OS fallback when unset). Runtime and lock must be per-user, private and fail closed if ownership cannot be established.
- The release metadata dataNamespace follows the product name; the native profile resolver uses appIdentifier, not product casing. No automatic migration, implicit read of another edition's credentials, or stable-feed reuse.

## Target policy
One immutable source commit and tag v1.0.1 across Windows x64, Linux x64, macOS x64 and macOS arm64. Native install formats and deterministic candidate asset names are defined in validate.mjs; no cross-architecture fallback. Each platform may independently build, verify and later contribute its own exact-version artifact. Never overwrite an accepted artifact with another build, or offer a previous-version artifact in a newer updater feed. Candidate records include source commit, target, version, tag, asset name, byte count and SHA-256; validation only checks record shape. Actual byte hash, CI provenance, platform installer behavior, license obligations and authorized signing must be verified separately. A platform that is not ready remains absent, not represented by a different platform's artifact.

Target suffixes belong in candidate asset names, not public tags. An unshipped architecture can be added to the same version only if the release commit and accepted bytes match. An independent platform version cadence would require an explicitly designed target-specific updater channel before activation. No tags, uploads, signed feeds or public releases are created by the preflight.

Offline checks: node release/validate.mjs; node --test release/validate.test.mjs.

## Verification-only workflow (publication disabled)
`.github/workflows/release.yml` is manual verification only (`workflow_dispatch`). Supply an exact `source_commit` matching the selected ref, the planned version tag, and optional target selection. No Git tag is created, no installation bytes or receipts are uploaded to Actions artifacts, and no GitHub Release is created, edited, or published. The reserved `unsigned-draft` intent fails closed until independently authorized. The workflow builds and inspects an extracted candidate and verifies normal launch; it does not prove actual OS installation or retention of those bytes after the runner exits.

Before public distribution, separately approve the signing/distribution policy and the private custody of the exact verified bytes. Use the release-candidate workflow's actual system install, installed notice-resource readback, and same-job candidate/system receipt binding; retain the same verified bytes through a reviewed, authorized transfer. Verify the source, complete target matrix (or explicitly approved missing targets), public tag and existing asset identity, and final download digest. An unsigned build has no independently verified Authenticode or Apple signing/notarization; checksums prove byte consistency, not publisher trust. The offline exporter is not publication authorization. Automatic updating remains disabled.
