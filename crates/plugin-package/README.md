# PIXH plugin packages

Verifies the canonical .piwp package envelope and detached Ed25519 signature against a caller-owned trust store, and provides a private Linux content-addressed package store. It depends on the sibling plugin contract. It does not download or execute plugins or contain signing secrets. The file store is deliberately unsupported on non-Linux platforms until an equivalent implementation is validated.

Run the package tests with `cargo test -p plugin-package`.
