"""Canonical release target metadata; no environment, I/O or authority.

Published source/asset pins are deliberately separate: these are only the
supported host/build/package tuples for the current release tooling.
"""
from types import MappingProxyType


# Stable order is part of the identity.json/existing release matrix contract.
# (runner OS, runner architecture, Rust triple, bundle format, hosted runner)
_TARGETS = MappingProxyType({
    "windows-x64": ("Windows", "X64", "x86_64-pc-windows-msvc", "nsis", "windows-2025"),
    "linux-x64": ("Linux", "X64", "x86_64-unknown-linux-gnu", "deb", "ubuntu-24.04"),
    "macos-x64": ("macOS", "X64", "x86_64-apple-darwin", "dmg", "macos-26-intel"),
    "macos-arm64": ("macOS", "ARM64", "aarch64-apple-darwin", "dmg", "macos-26"),
})

# Preserve existing consumers' tuple layouts without duplicating literal data.
POLICY = MappingProxyType({target: row[:4] for target, row in _TARGETS.items()})
RUNNERS = MappingProxyType({target: (row[4], row[1], row[2])
                            for target, row in _TARGETS.items()})
HOSTS = MappingProxyType({target: row[:2] for target, row in _TARGETS.items()})
_BUNDLE_EXTENSIONS = MappingProxyType({"nsis": "exe", "deb": "deb", "dmg": "dmg"})
ARTIFACT_EXTENSIONS = MappingProxyType({target: _BUNDLE_EXTENSIONS[row[3]]
                                       for target, row in _TARGETS.items()})
