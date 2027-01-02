# Upstream pi tracking

Pixh is a pi client with its own desktop design, not a fork of pi's source and
not a copy of `pi-agent-desktop`. Its pi layer follows the same upstream
packages so protocol, agent-loop and provider improvements can arrive from pi
instead of being reimplemented indefinitely.

## What the reference does

Reviewed `ojbkxc/pi-agent-desktop` at commit `8097bbd` (2026-12-31). Its
`package.json` declares these packages as direct dependencies at one exact
version (`1.10.0` at that commit):

`pi-agent-core`, `pi-ai`, `pi-codemode`, `pi-coding-agent`, `pi-mcp`,
`pi-schema`, `pi-telemetry`, `pi-tui` (all `@earendil-works/*`).

Three mechanisms keep that dependency honest:

1. `scripts/pi-packages.mjs` derives the scoped package list from
   `package.json`, so adding a pi package cannot silently omit it from install
   or packaging steps.
2. `lib/pi-packages.test.mjs` requires every pi package in the tree to be a
   direct dependency at its locked version and rejects a second nested copy.
   This matters because older pi packages used caret ranges internally, which
   could mix incompatible versions during a fresh install.
3. `.github/workflows/component-updates.yml` runs nightly, resolves released
   component versions, installs every pi package with `npm install --save-exact`,
   runs tests and either publishes through its guarded path or opens a review
   pull request.

The reference also packages a Node runtime and the installed pi closure with
its desktop app, and keeps pi's TUI behavior as the compatibility reference for
extensions. Pixh adopts the dependency discipline and update cadence, not the
reference's UI or runtime layout.

## Pixh policy

- `pi-runtime/package.json` is the only list of upstream pi packages.
- Every `@earendil-works/pi-*` dependency is exact and all share one version.
  The lockfile may contain no nested or extra copies.
- The lockfile is generated only by npm. Updates install exact versions from
  npm, then run the pin tests and an actual import probe.
- Upstream publishes a new line -> scheduled workflow installs and validates it
  -> review pull request -> normal CI and release gates. No automatic release
  and no tag or asset overwrite.
- The existing [pi compatibility workflow](../.github/workflows/pi-upstream.yml)
  already exercises the optional local pi entry against the baseline and npm
  `latest` daily. The lockstep pin lane adds a reproducible exact closure and a
  reviewed update pull request; both checks complement each other.
- Pixh-specific behavior stays outside upstream internals. No `node_modules`
  patching and no private-method patches.

The current lane pins upstream **1.12.0** (checked against npm `latest` on
2027-01-02). The reference checkout was at 1.10.0, so Pixh starts on the newer
upstream line rather than copying the reference's older pin.

## Files

- `pi-runtime/package.json`, `pi-runtime/package-lock.json`: exact pins and the
  full transitive closure.
- `pi-runtime/scripts/upstream.mjs`: lock inspection, version ordering, registry
  lookup, GitHub outputs and exact npm update command.
- `pi-runtime/probe.mjs`: imports every installed upstream pi package and
  reports its actual version.
- `pi-runtime/test/upstream-pi.test.mjs`: pin, drift, nesting and update-check
  tests; also run by the normal source-verification workflow.
- `.github/workflows/pi-upstream-sync.yml`: nightly/manual verification and
  review-PR automation.

## Integration stages

1. **Pinned SDK lane (landed here).** Upstream packages are installed and
   loadable, lockstep pins are enforced, drift is visible and updates can be
   proposed automatically.
2. **Optional local pi entry (already on main).** `apps/pi/extension.mjs`
   registers `/pixh` inside the user's installed pi, serves a private loopback
   page, and lets Pixh preview branches, send and stop with terminal approval.
   The user-installed pi owns models, tools and version; v1.0.3 installers do
   not include this entry. The built-in native Rust model runtime remains the
   default for the packaged workbench.
3. **Packaged closure.** Bundle the pinned Node runtime and pi package closure
   into signed installers, then extend notice/provenance and installed-byte
   audits before enabling the local pi entry inside public packages. The
   lockstep pin lane is the version authority for that future closure.
