"""Fixed build-policy selection for reviewed Pixh product release intents.

Pure policy only. Callers must authenticate the workflow/dispatch and bind the
tracked version, source, tree and run before invoking this policy. An overlay
or receipt cannot choose its own feature set.
"""
from dataclasses import dataclass
import hashlib
import json

OLD_REPLACEMENT_INTENT = "encrypt-replacement-v1.0.1"
NEW_V104_INTENT = "publish-new-v1.0.4"
RESET_V101_INTENT = "new-reset-v1.0.1"
TEAM_EXECUTION_ACCEPTANCE_INTENT = "verify-team-execution-product-v1"

_MODEL_CAPABILITIES = ("pixh-main", "pixh-transcript", "pixh-model")
_TEAM_CAPABILITIES = (*_MODEL_CAPABILITIES, "pixh-team-product")
_EXECUTION_CAPABILITIES = (*_TEAM_CAPABILITIES, "pixh-team-execution-product")
_TEAM_ASSETS = (
    "../index.html", "../styles.css", "../pixh.png", "../app.mjs",
    "../bridge.mjs", "../state.mjs", "../team-manual-lifecycle.mjs", "../markdown.mjs",
)


@dataclass(frozen=True)
class ProductPolicy:
    version: str
    intent: str
    features: str
    overlay: str
    receipt: str
    capabilities: tuple
    frontend_assets: tuple | None

    def expected_overlay(self):
        result = {"app": {"security": {"capabilities": list(self.capabilities)}}}
        if self.frontend_assets is not None:
            result["build"] = {"frontendDist": list(self.frontend_assets)}
        return result


def _model(version, intent):
    return ProductPolicy(
        version, intent, "native-model-runtime,tauri/custom-protocol",
        "apps/desktop/src-tauri/tauri.model-runtime-overlay.json",
        "pixh-native-model-build-v1.json", _MODEL_CAPABILITIES, None,
    )


def _execution(version):
    # A private acceptance intent, not a selected release or signing mode.
    return ProductPolicy(version, TEAM_EXECUTION_ACCEPTANCE_INTENT,
        "native-team-execution-product,tauri/custom-protocol",
        "apps/desktop/src-tauri/tauri.team-execution-product-overlay.json",
        "pixh-native-team-execution-acceptance-build-v1.json",
        _EXECUTION_CAPABILITIES, _TEAM_ASSETS)


_POLICIES = {
    ("1.0.1", TEAM_EXECUTION_ACCEPTANCE_INTENT): _execution("1.0.1"),
    ("1.0.4", TEAM_EXECUTION_ACCEPTANCE_INTENT): _execution("1.0.4"),
    ("1.0.1", OLD_REPLACEMENT_INTENT): _model("1.0.1", OLD_REPLACEMENT_INTENT),
    ("1.0.1", RESET_V101_INTENT): ProductPolicy(
        "1.0.1", RESET_V101_INTENT, "native-team-product,tauri/custom-protocol",
        "apps/desktop/src-tauri/tauri.team-product-overlay.json",
        "pixh-native-team-reset-build-v1.json", _TEAM_CAPABILITIES, _TEAM_ASSETS,
    ),
}


def _workspace(os_name):
    plugins = ("pixh-plugin-management",) if os_name == "linux" else ()
    project = "pixh-macos-project-metadata" if os_name == "macos" else "pixh-project-product"
    return ProductPolicy(
        "1.0.4", NEW_V104_INTENT, f"native-workspace-{os_name},tauri/custom-protocol",
        f"apps/desktop/src-tauri/tauri.workspace-{os_name}-overlay.json",
        "pixh-native-workspace-build-v1.json",
        (*_MODEL_CAPABILITIES, "pixh-model-discovery", *plugins, "pixh-team-product",
         "pixh-team-execution-product", "pixh-team-wave-product", project), _TEAM_ASSETS,
    )


_WORKSPACES = {
    "linux-x64": _workspace("linux"),
    "windows-x64": _workspace("windows"),
    "macos-x64": _workspace("macos"),
    "macos-arm64": _workspace("macos"),
}


def workspace_overlays(root, tracked):
    """Bind all target selections to one common digest for the four-party handoff."""
    texts, rows = {}, []
    for target, policy in sorted(_WORKSPACES.items()):
        path = root / policy.overlay
        if path.resolve(strict=True) != path or path.stat().st_size > 4096:
            raise ValueError("workspace-overlay-path")
        texts[target], digest = verified_overlay(policy, path.read_bytes(), tracked(policy.overlay))
        rows.append([target, policy.features, policy.overlay, digest])
    binding = json.dumps(rows, separators=(",", ":")).encode("ascii")
    return texts, hashlib.sha256(binding).hexdigest()


def resolve_product_policy(version, intent, target=None):
    if type(version) is not str or type(intent) is not str:
        raise ValueError("product-policy-scope")
    if version == "1.0.4" and intent == NEW_V104_INTENT and type(target) is str and target in _WORKSPACES:
        return _WORKSPACES[target]
    if target is not None:
        raise ValueError("product-policy-scope")
    try:
        return _POLICIES[(version, intent)]
    except KeyError:
        raise ValueError("product-policy-scope") from None


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("product-overlay-duplicate-key")
        result[key] = value
    return result


def verified_overlay(policy, raw, tracked):
    """Admit exact raw checked-out overlay bytes against independently read Git bytes.

    This function does not authenticate the Git read or a receipt. The caller
    must independently verify exact authorized source/checkout and ordinary
    file custody. Return text plus SHA256, not a feature authorization.
    """
    if type(policy) is not ProductPolicy or (policy not in _WORKSPACES.values() and
            policy != resolve_product_policy(policy.version, policy.intent)):
        raise ValueError("product-policy-scope")
    if type(raw) is not bytes or type(tracked) is not bytes or not 0 < len(raw) <= 4096:
        raise ValueError("product-overlay-size")
    if raw != tracked:
        raise ValueError("product-overlay-git-blob")
    try:
        source = raw.decode("utf-8")
        parsed = json.loads(source, object_pairs_hook=_unique_object)
    except (UnicodeError, ValueError, RecursionError) as exc:
        raise ValueError("product-overlay-invalid") from exc
    if parsed != policy.expected_overlay():
        raise ValueError("product-overlay-invalid")
    return source, hashlib.sha256(raw).hexdigest()
