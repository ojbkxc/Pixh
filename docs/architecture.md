# Pixh architecture (v1.0.3)

This repository has a fresh history and contains independently authored implementation, not a clone of the older desktop project. The compatibility edition remains in the original repository. Third-party dependencies are pinned and attributed; their notices are inventoried separately from any legal-compliance conclusion.

## Boundaries

- **pixh-core** owns pure Rust execution state: fenced dispatch, cancellation, result review and replay intent. It emits intent only; a trusted host commits a transition durably before acting. Unknown dispatch remains uncertain and is never retried automatically.
- **pixh-host** provides OS-resolved profile admission, exclusive OS locking and the zero-dependency credential vault. The renderer never chooses an arbitrary profile path or reads stored credentials back.
- **pixh-store** is the durable SQLite catalog: workspaces, scoped transcript ledger, hash-chained request journal, team catalog and dispatch records, opt-in provider profiles, request-governance settings, and explicit project-storage lineage. Prior unreleased journals and schemas fail closed rather than being silently overwritten or migrated.
- **pixh-project** bounds native project access and search. Paths are authorized through platform-specific project grants rather than renderer-supplied absolute paths; normal project execution remains opt-in and platform capabilities differ.
- **pixh-tool-broker** defines one-shot workspace tool contracts, durable idempotent receipts and the opt-in project tool protocol. It does not grant ambient shell or write authority.
- **pixh-provider** implements bounded HTTP/SSE transport, DNS endpoint admission, credential custody, volatile profile activation inputs, OpenAI-compatible Chat Completions and Anthropic Messages streaming, `/v1/models` discovery, usage accounting and typed project-tool protocol records. A transport library does not by itself authorize a request.
- **pixh-runtime** coordinates the native worker, explicit profile activation, admitted run bindings, cancellation, crash recovery, project evidence and the six-way team execution pool. Remote outcomes that cannot be proven remain uncertain and block silent resubmission.
- **pixh-team** provides the team catalog DAG and concurrency primitives, capped at six members. Team execution stays behind separate native consent and product-capability gates.
- **pixh-package**, **language-service**, **plugin-contract**, **plugin-package** and **plugin-manager**: candidate package verification, bounded LSP 3.17 JSON-RPC with a sandboxed stdio child-process host (`env_clear`, explicit allowlist, no shell), signed plugin package inspection, and reviewed management-only lifecycle operations on supported platforms. WASM activation and network plugin download are intentionally not enabled.
- **apps/desktop** is a dependency-free static workbench (`index.html`, `styles.css`, `state.mjs`, `bridge.mjs`, `markdown.mjs`, `app.mjs`) with a GPT-style light/dark layout, local notes, branch navigation, safe Markdown rendering, search, drafts, task filters and explicit separation between local notes and native conversations. Its Tauri host connects only verified native commands to the Rust actor under strict URL checks and capability ACLs. Product builds use explicit overlays for `native-model-runtime`, team, project and team-execution capabilities; ordinary startup keeps these powers off until the user reviews native consent.
- **release/** treats `identity.json` as the single version authority and mirrors it in Cargo. It contains offline guards and hosted-workflow tooling for candidate verification, notice resources, native smoke tests, encrypted handoff, independent signing custody, publisher verification, checksum generation and create-only publication. `publication` remains disabled for the Tauri updater; no automatic update endpoint or OS code-signing certificate is configured.
- **pi-runtime/** is the upstream pi SDK lane. All eight `@earendil-works/pi-*` packages are direct exact dependencies at one lockstep version, with no nested copies. A nightly GitHub workflow checks npm, installs a newer line exactly, runs pin tests plus a real import probe and exports a tested lockfile patch for main. The development desktop connects to the optional `/pixh` entry (`apps/pi`) that drives a user-installed pi over private loopback; public v1.0.3 installers do not bundle that entry or a Node runtime yet. See [upstream-pi.md](upstream-pi.md).

## Release state

- The protected `.github/workflows/new-release.yml` workflow builds, verifies and signs v1.0.3 on GitHub-hosted runners for Windows x64, Linux x64, macOS Intel and macOS Apple Silicon. No Rust build is required on the maintainer workstation.
- Each target is built and exercised by the workflow, encrypted for a separate signing custodian, signed with the Pixh detached updater key, encrypted again for an independent publishing custodian, and only then eligible for the final create-only publication job.
- A public release contains four installers, four `.sig` sidecars and `SHA256SUMS.txt`. Earlier tags and release assets are immutable and are guarded as protected release identities.
- These are **unsigned OS packages with detached updater-format signatures**. They are not Authenticode-signed, Apple-notarized or served by an enabled automatic updater. Detached signature verification proves consistency with the project key; it does not establish operating-system publisher trust.

## Verification

CI runs the release identity checks, the Node workbench suite, Python release guards, Rust formatting, Clippy and tests across library and desktop targets, native WebView smoke rehearsals, disposable-runner install checks and the protected publication path. Local loopback fixtures, frontend simulations and installer byte checks are separate evidence from external-provider behavior or real-world trust.

## Remaining product boundaries

Interactive terminal/PTY execution, unrestricted write/edit agent loops, MCP marketplace integration, unattended team autopilot and WASM plugin execution are not enabled. Commercial OS signing certificates, Apple notarization and an updater endpoint remain release-owner decisions outside the source tree.
