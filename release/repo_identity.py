"""Canonical Pixh identity and exact case-insensitive GitHub name comparison."""
REPOSITORY = "ojbkxc/Pixh"
REPOSITORY_ID = 1519224815


def same_repository(value):
    # GitHub repository paths are case-insensitive; do not accept aliases,
    # prefixes, Unicode lookalikes, different owners or extra path components.
    return isinstance(value, str) and value.isascii() and value.lower() == REPOSITORY.lower()
