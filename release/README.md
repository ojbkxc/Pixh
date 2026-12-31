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

## Unsigned release workflow (hint-style)
`.github/workflows/release.yml` publishes unsigned GitHub Releases following the same no-certificate model as `hint`:
- Pushing a `v*` tag matching `release/identity.json` runs full verification, builds and smoke-tests all four targets via `release/private_candidate.py --normal-launch`, stages canonical `Pixh-<version>-<target>.<ext>` installers via `release/export_unsigned_release.py`, and creates the GitHub Release with LF-only `SHA256SUMS.txt` and honest unsigned release notes.
- Manual `workflow_dispatch` supports `verify-only` (default; no artifact upload or release mutation), `unsigned-draft`, and `unsigned-release`, with optional `source_commit` (must match the selected ref when supplied) and single-target `targets` selection for attaching a missing architecture to an existing release.
- Existing installer assets are never overwritten (`--clobber` is used only for `SHA256SUMS.txt`). No Authenticode or Apple notarization certificate is configured, and automatic updating remains disabled.

## Independent audit of the already-published v1.0.1
The manual-only `public-release-audit.yml` workflow verifies the exact public release bytes against the reviewed, pinned `public_release_v1_0_1_audit.json` manifest. It checks out the audit harness and published source separately, performs an actual install/normal launch/reopen/removal on a disposable GitHub-hosted runner, and verifies public metadata and local file hashes again afterward. It does not rebuild installers, upload artifacts, create or move tags, edit a Release, or authorize public distribution. Use an exact reviewed audit commit matching the selected ref; the verification intent is `verify-public-byte-install`.

The resulting audit records are independent of the original publication run and earlier private candidate receipts. The macOS scope is an owned user app copy; Windows uses the native per-user package, Linux DEB. None of these audits establishes signing, notarization, Gatekeeper/SmartScreen trust or legal compliance. Failure must remain visible; no existing release evidence may be substituted for a missing target.
