# `plugin-manager` (management-only, zero WASM execution)

Standalone process-local reviewed plugin catalog manager built directly on
`plugin-contract` and `plugin-package` with **zero new external dependencies**.

## Boundaries

- **Management-only**: Actions are `Install`, `Update`, `Disable`,
  `ReopenInactive`, `Remove`, and single-step `Rollback`. There is **no**
  `Enable` or `Activate` state and no WASM worker execution authority.
- **No network / daemon / private signing keys**: Verified offers are supplied
  in memory as signed `.piwp` bytes (`OfferCatalog`, capped at 64 unique IDs /
  64 MiB).
- **Reviewed confirmation**: Staging computes the exact `expected_after_stamp`,
  `CapabilityDiff`, CSPRNG `challenge`, canonical `review_sha256`, and a 30s
  monotonic expiry without writing to disk. Applying consumes the one-shot
  challenge, requires an opaque move-only `OwnerConfirmation` produced from an
  interactive Linux terminal (`approve <review_sha256>` / `cancel <review_sha256>`),
  and performs authoritative readback via `PluginStore::inspect_verified_metadata`.
- **Fail-closed recovery**: Pending `catalog.next`, on-disk tampering, or
  revoked trust flips `inventory` to `NeedsRecovery` with empty rows. Only
  explicit `discard_pending_recovery` clears an unpublished candidate.
- **Platform support**: Linux ordinary non-root owner only. Non-Linux platforms
  return `ManagerError::UnsupportedPlatform`.
