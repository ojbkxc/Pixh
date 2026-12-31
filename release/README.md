# Pixh release identity
The single version source is release/identity.json; the first selected release is v1.0.1. The public repository is ojbkxc/PIXH. Every build must derive its version, binary/product identity and release tag from this source, never another repository's version or feed. No installer, updater endpoint, public signing key or private signing configuration is enabled by this document.

## Runtime identity boundary
- Product/display name: Pixh. Native executable: pixh (pixh.exe on Windows); app/bundle ID: com.ojbkxc.pixh.
- Windows: resolve user data under the OS known LocalAppData folder, namespace Pixh; separate config, data, cache and runtime subdirectories.
- macOS: resolve Application Support and Caches using the OS user directories, namespace com.ojbkxc.pixh. Do not use another edition's bundle ID or import its data implicitly.
- Linux: resolve XDG_CONFIG_HOME, XDG_DATA_HOME, XDG_CACHE_HOME and XDG_RUNTIME_DIR with the documented OS fallbacks where applicable; use a distinct pixh namespace. Runtime and lock must be per-user, private and fail closed if ownership cannot be established.
- These are requirements for implementation, not claims that the runtime exists. No automatic migration, implicit read of another edition's credentials, or stable-feed reuse.

## Target policy
One immutable source commit and tag v1.0.1 across Windows x64, Linux x64, macOS x64 and macOS arm64. Native install formats and deterministic candidate asset names are defined in validate.mjs; no cross-architecture fallback. Each platform may independently build, verify and later contribute its own exact-version artifact. Never overwrite an accepted artifact with another build, or offer a previous-version artifact in a newer updater feed. Candidate records include source commit, target, version, tag, asset name, byte count and SHA-256; validation only checks record shape. Actual byte hash, CI provenance, platform installer behavior, license obligations and authorized signing must be verified separately. A platform that is not ready remains absent, not represented by a different platform's artifact.

Target suffixes belong in candidate asset names, not public tags. An unshipped architecture can be added to the same version only if the release commit and accepted bytes match. An independent platform version cadence would require an explicitly designed target-specific updater channel before activation. No tags, uploads, signed feeds or public releases are created by the preflight.

Offline checks: node release/validate.mjs; node --test release/validate.test.mjs.
