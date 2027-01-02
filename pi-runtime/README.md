# Pixh upstream pi runtime pins

This private package is Pixh's upstream pi SDK lane. It pins every
`@earendil-works/pi-*` package used by the client to one exact, lockstep
version and keeps the npm lockfile as the install authority.

Current pins: `1.12.0` for `pi-agent-core`, `pi-ai`, `pi-codemode`,
`pi-coding-agent`, `pi-mcp`, `pi-schema`, `pi-telemetry` and `pi-tui`.
The required Node.js version is `>=22.19.0`.

## Commands

```sh
cd pi-runtime
npm ci --no-audit --no-fund
npm test
npm run probe
npm run upstream:check
```

- `npm test` rejects ranges, version drift, missing direct pins, nested pi
  copies and transitive pi packages that are not pinned directly.
- `npm run probe` imports all eight installed packages and prints the actual
  loaded versions.
- `npm run upstream:check` asks the npm registry for each package's `latest`
  tag. It fails closed if upstream publishes mismatched versions.
- `npm run upstream:update` installs the same new exact version for every
  package with `npm install --save-exact`, then re-verifies the pins. Review and
  commit `package.json` plus `package-lock.json`; never hand-edit the lockfile.

The scheduled [upstream pi sync](../.github/workflows/pi-upstream-sync.yml)
runs the same checks nightly, installs an available update, verifies it and
exports a reviewed dependency patch for main without creating any branch. It never publishes a Pixh release by itself.

## Boundary

Upstream owns the pi SDK, protocol types, agent loop and tool semantics. Pixh
owns its desktop workbench, consent, durable storage and release custody. Do
not patch files inside `node_modules`; keep Pixh-specific behavior outside the
SDK or propose generally useful changes upstream.

Main already has an optional source-mode local pi entry (`apps/pi`, opened with
`/pixh`) that drives the user's installed pi. This package is the exact,
reproducible upstream SDK closure for compatibility checks and eventual bundled
runtime support. It is not included in the v1.0.3 installers and does not
replace the built-in native Rust model path. See
[the upstream pi design note](../docs/upstream-pi.md).
