"""Tagless private Windows combined-workspace acceptance admission."""
from product_build_policy import WINDOWS_COMBINED_ACCEPTANCE_INTENT as INTENT
import private_installed_product_context as shared

_POLICY=shared.WINDOWS
WORKFLOW,WORKFLOW_PATH,REF,ENV,ENTRYPOINT,TARGET,SCHEMA,BUILD_SCHEMA=(
    _POLICY.workflow,_POLICY.path,_POLICY.ref,_POLICY.env,_POLICY.entrypoint,
    _POLICY.target,_POLICY.schema,_POLICY.build_schema)
BASE=shared.BASE
OLD_ENV=tuple(k for k in shared.OLD_ENV if k!=ENV)

def requested(env):return shared.requested(env,_POLICY)
def is_context(value):return shared.is_context(value,_POLICY)
def checked(context):return shared.checked(context,_POLICY)
def admit(env,event,checkout,identity,overlay_raw,overlay_git):
    return shared.admit(env,event,checkout,identity,overlay_raw,overlay_git,_POLICY)
def build_record(context,baseline,native):return shared.build_record(context,baseline,native,_POLICY)
