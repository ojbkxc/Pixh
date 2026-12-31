# PIXH language service

Original Rust LSP framing, JSON-RPC classification, request lifecycle, typed documents, position conversion and bounded navigation/diagnostic primitives. Protocol messages are untrusted; opaque target URIs are not opened. A connection does not start an external language server, run a tool, or access user files. The opt-in synthetic stdio integration uses a fixed test peer rather than a real server.

Run `cargo test -p language-service --features synthetic-stdio` to include the synthetic transport acceptance.
