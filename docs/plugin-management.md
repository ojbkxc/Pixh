# Local signed plugin management (Linux candidate)

The explicit `native-plugin-management` desktop feature is a reviewed management-only candidate. It uses the existing signed package manager and native GTK file/dialog path. It does not execute plugins, download packages, grant arbitrary filesystem access, or enable a plugin runtime. Normal builds cannot invoke these commands. Windows/macOS management remains unavailable until equivalent native ownership/consent is implemented and tested.

## Trusted source selection

There are no built-in or silently restored trust keys. Use the native **Open plugin management** action to choose a bounded JSON file containing public signing-source information. The format is:

```json
{
  "schemaVersion": 1,
  "sources": [
    {
      "sourceId": "example_source",
      "signerId": "example_signer",
      "publicKeyHex": "<independently verified 64 lowercase hexadecimal Ed25519 public-key characters>",
      "pluginIds": ["example.plugin"]
    }
  ]
}
```

The placeholder is intentionally invalid. Do not invent a key or trust an unverified one. Obtain the publisher's actual public key via an independently trusted channel and check the displayed SHA-256 fingerprint and every permitted plugin ID before approving. This file contains **public** keys only, never a private key, credential, download URL, code or approval instruction. Up to eight sorted unique sources and 32 sorted unique allowed plugin IDs are supported; the native review must display every entry without truncation, otherwise the session is refused. Trust is explicit for the current session only. After closing it or restarting Pixh, choose the reviewed descriptor again to inspect retained installed packages.

## Reviewed lifecycle

1. Open the management session with the native trust review.
2. Choose an approved source ID and use the native file picker to select a local signed `.piwp` package. Pixh verifies the real signature, manifest and payload against the exact approved source. Importing an offer is volatile and does not install it.
3. For install, update, disable, reopen inactive, rollback or remove, review the actual before/after package identity, signer fingerprint, SHA-256 and capability changes in the native dialog. The exact catalog revision and review expire or refuse if stale.
4. Refresh the verified catalog after any unknown outcome. There is no automatic retry. A tampered or untrusted installed package produces **NeedsRecovery**; management refuses until recovery is independently resolved.
5. Closing the session revokes the owner and drops the volatile offers/trust configuration. The installed management catalog remains in the private application profile, never in a renderer-specified directory.

This candidate intentionally does not expose a plugin runtime, remote marketplace, persistent trust enrollment, generic shell, automated install, or renderer approval boolean. Native GUI acceptance, packaged feature delivery and Windows/macOS support remain separate gates from the existing Rust synthetic lifecycle tests.
