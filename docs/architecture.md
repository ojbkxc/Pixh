# Pixh initial architecture (v1.0.1 development)

This repository has a fresh history and contains independently authored implementation, not a clone of the older desktop project.
The compatibility edition remains in the original repository. Existing original modules may be considered for inclusion after source provenance and dependency attribution review; the old UI, runtime server, upstream source, assets and history are not imported.

## Boundaries

- pixh-core: pure Rust workspace execution state, fenced dispatch, cancellation, result review and replay. It emits intent only; a trusted host must commit the transition durably before acting. Unknown dispatch remains uncertain and is not automatically retried.
- pixh-host: real OS-resolved profile admission and exclusive OS file lock. The renderer never chooses an arbitrary profile path or receives credentials.
- pixh-store: the single SQLite catalog, scoped transcript ledger, and durable request journal, combining original transactional revision/cancellation/replay semantics with the coworker-designed multi-workspace, selection, titles and authority boundary. SHA-256 uses the shared pinned implementation instead of a second hand-written algorithm. The host and store have no circular dependency. Prior unreleased journal files are explicitly refused, never overwritten or deleted; no automatic migration.
- pixh-provider and pixh-package: common Rust stream parser, bounded HTTP transport (`transport.rs`), in-memory credential custody (`custody.rs`, `profile.rs`), target/source/version package evidence, safe paths and byte validation for all platforms. These libraries do not grant model execution, signature or install authority.
- plugin-contract, plugin-package, and plugin-manager: signed package contract, metadata-only verified inspection (`VerifiedMetadata`), and management-only reviewed terminal confirmation without executing WASM payloads, downloading over the network, or activating plugins.
- apps/desktop: original zero-dependency static workbench with a clean-room ChatGPT-style light/dark UI, conversation search/delete, and manual task board. Local data represents user-authored notes and manually managed tasks, not model responses or native state. The typed bridge rejects malformed and cross-scope records. The Tauri native shell (`apps/desktop/src-tauri`) connects guarded catalog IPC commands (including workspace create/select, run queue, and local queued-run cancel) to `pixh-store::CatalogActor` under strict main-window URL checks and capability ACLs.
- release/identity.json: single canonical planned release identity; Cargo mirrors the version and a test rejects version drift. No updater, signature, installer or public release is enabled.

## Next acceptance steps

1. ~~Implement and exercise durable native storage and an authenticated command boundary over the Rust aggregate.~~ (Merged into the single SQLite-backed `pixh-store`; local rollback, crash recovery and preserved multi-workspace/transcript tests pass.)
2. ~~Connect the Tauri shell to the durable native workspace catalog with guarded IPC commands.~~ (Wired via `apps/desktop/src-tauri/src/host.rs` and `pixh-store::CatalogActor` with capability ACLs; real WebView end-to-end verification remains.)
3. Connect explicit provider adapters and real streaming with typed cancellation over `pixh-provider::transport` and in-memory custody. Never display synthetic assistant replies as real results.
4. Validate native builds on each supported architecture, actual installation and update behavior, notice attribution, and independent signing before publication.

Current tests verify pure Rust transitions, durable SQLite transactions and hash-chained journal roundtrips, authority/recovery/tamper refusal, a real host child-process lock/recovery, Tauri host restart persistence and input validation, signed plugin package/manager terminal confirmation (Linux PTY), frontend state/bridge parity and release identity shape. They are not installer or native WebView acceptance.
