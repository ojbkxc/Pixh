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
`.github/workflows/release.yml` follows the same unsigned publication model as `hint` (no paid Windows Authenticode or Apple signing/notarization certificates, no automatic updater keys required): pushing a `v*` tag matching `release/identity.json` (or running `workflow_dispatch` with `tag`, optional single-target `targets`, and optional `draft`) verifies the exact tag commit, builds and smoke-tests each selected platform via `release/private_candidate.py --normal-launch`, stages canonical `Pixh-<version>-<target>.<ext>` installers via `release/export_unsigned_release.py`, and publishes the installers with LF-only `SHA256SUMS.txt` and honest unsigned release notes. Existing release installers are never overwritten (`--clobber` is used only for `SHA256SUMS.txt` when adding a previously missing target).

