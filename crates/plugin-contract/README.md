# PIXH plugin contract

Defines canonical manifests, capability negotiation and typed input/output for isolated WebAssembly plugins and static data packs. This crate is deliberately pure: it provides no filesystem, network, process, signature or WebAssembly runtime. A validated manifest or negotiated offer is not permission to execute a plugin.

The original v1 wire and signing domain are kept unchanged for compatibility within PIXH's existing independently authored contract; they are not legacy application code. Actual execution requires a host that enforces policy and isolation.

Run the contract tests with `cargo test -p plugin-contract`.
