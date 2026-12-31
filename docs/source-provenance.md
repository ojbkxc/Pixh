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

The current source graph inventory checks the exact 448 registry archives against the workspace lock; 413 archives contain original notice text and 35 lack standalone original notice files. The manifest and 247 hash-named original texts preserve that evidence without claiming coverage for the missing originals. Repository-level license evidence, bundled native/system resources and the actual installer payload remain separate acceptance steps. This is not legal clearance or final distribution coverage.
