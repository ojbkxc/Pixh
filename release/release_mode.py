"""Exact release mode/version mapping; no implicit unknown release scope."""
from target_policy import ARTIFACT_EXTENSIONS

OLD_INTENT = "encrypt-replacement-v1.0.1"
NEW_INTENT = "publish-new-v1.0.4"
_MODES = {
    OLD_INTENT: ("1.0.1", "Pixh release candidate verification", ".github/workflows/release.yml"),
    NEW_INTENT: ("1.0.4", "Pixh protected new release", ".github/workflows/new-release.yml"),
}
VERSIONS = ("1.0.1", "1.0.2", "1.0.3", "1.0.4")


def require_version(version):
    if type(version) is not str or version not in VERSIONS:
        raise ValueError("unsupported-release-version")
    return version


def version_for_intent(intent):
    if type(intent) is not str or intent not in _MODES:
        raise ValueError("unsupported-release-intent")
    return _MODES[intent][0]


def workflow_for_intent(intent):
    version_for_intent(intent)
    return _MODES[intent][1:]


def installer_name(version, target):
    require_version(version)
    if target not in ARTIFACT_EXTENSIONS:
        raise ValueError("unsupported-release-target")
    return f"Pixh-{version}-{target}.{ARTIFACT_EXTENSIONS[target]}"
