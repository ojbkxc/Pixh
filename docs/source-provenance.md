# Source provenance and notice scope

New PIXH history is separate. The original crate candidates below were independently developed in the project owner's previous development repository. They were reviewed against the last compatible source baseline and the pinned Pi and Orca reference trees before selective extraction. No upstream application source, old UI, runtime host, history, assets or lockfiles are imported.

The review compared exact source blob identities and normalized sequences of ten substantive source lines across 58,641 reference source files; no matches were found for the candidate Rust crate sources. This is useful comparison evidence, not a legal guarantee of originality.

| Original module | Function | Development snapshot |
| --- | --- | --- |
| plugin-contract | Pure plugin manifest and capability contract | R111, 8810ef03d27a75bb59c077839a280d52874a4f6f |
| plugin-package | Detached signature/package verification and private Linux store | R111, same snapshot |
| language-service | LSP framing, JSON-RPC and bounded protocol primitives | R111, same snapshot |

Only vetted source/tests and dependency declarations were extracted. Package versions and common dependency pins are centralized in the fresh workspace; new documentation replaces older integration material. Their inclusion does not activate or execute plugins, language servers or models.

The hash-named third-party notices under third-party-notices/rust cover the dependency set for these crates and the shared package library as recorded by the lock generation. The current manifest documents exact registry archives and notice text hashes for the previously reviewed shared Rust library set; the original extraction manifest remains in Git history. The reusable offline tool verifies registry archives and deduplicates exact notice bytes. It is not a legal clearance or complete installer/SBOM claim. Future dependencies and final platform payloads must be audited separately.

The current source graph inventory checks all 468 exact registry archives against the workspace lock; 430 archives contain original notice text and 38 lack standalone original notice files. The archive manifest preserves 264 deduplicated original texts. A separately bound repository supplement documents pinned upstream originals for 32 of the 38 missing-archive cases, adding three unique texts. Of the six remaining repository gaps, five have additional package-source, same-commit sibling, or exact source-header evidence; field-offset still lacks original attribution text despite an exact source/tag match. See the separately bound remaining-source-evidence.json and docs/installer-resource-audit.md. All 38 missing standalone archive notices remain recorded; 270 original or explicitly identified official reference texts are retained without claiming legal clearance. Repository-level observations are not a substitute for distribution license review; in particular an upstream statement concerning Apple SDK-derived material warrants separate review. Actual native/system resources and installer payloads remain separate acceptance steps. This is not legal clearance or final distribution coverage.
