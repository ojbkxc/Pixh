# PIXH initial architecture (v1.0.1 development)

This repository has a fresh history and contains independently authored implementation, not a clone of the older desktop project.
The compatibility edition remains in the original repository. Existing original modules may be considered for inclusion after source provenance and dependency attribution review; the old UI, runtime server, upstream source, assets and history are not imported.

## Boundaries

- pixh-core: pure Rust workspace execution state, fenced dispatch, cancellation, result review and replay. It emits intent only; a trusted host must commit the transition durably before acting. Unknown dispatch remains uncertain and is not automatically retried.
- pixh-host: Rust profile admission, exclusive OS file lock, pure-std hash-chained durable journal (`journal-v1.log`, staging recovery guard, atomic replace, SHA-256 readback), and authenticated `HostService`/`HostAuthority` command boundary emitting canonical JSON matching `apps/desktop/bridge.mjs`. The native application resolves its own app-data directory. A renderer must never choose an arbitrary profile path or receive credentials.
- apps/desktop: original zero-dependency static workbench with a clean-room ChatGPT-style light/dark UI, conversation search/delete, and manual task board. Local data represents user-authored notes and manually managed tasks, not model responses or native state. The typed bridge rejects malformed and cross-scope records. No native backend is connected yet.
- release/identity.json: single canonical planned release identity; Cargo mirrors the version and a test rejects version drift. No updater, signature, installer or public release is enabled.

## Next acceptance steps

1. ~~Implement and exercise durable native storage and an authenticated command boundary over the Rust aggregate.~~ (Done in `pixh-host` via `storage.rs` and `boundary.rs`, zero external dependencies.)
2. Connect the real static workbench to an actual native WebView host with a private profile. Verify conversation and team state roundtrips and cancellation in the native UI.
3. Implement explicit provider adapters and real streaming with typed cancellation. Never display synthetic assistant replies as real results.
4. Validate native builds on each supported architecture, actual installation and update behavior, notice attribution, and independent signing before publication.

Current tests verify pure Rust transitions, durable hash-chained journal roundtrips, authority/recovery/tamper refusal, a real host child-process lock/recovery, frontend state/bridge parity and release identity shape. They are not installer or native WebView acceptance.
