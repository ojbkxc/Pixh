//! Exact non-default Mac metadata IPC. No read_project_text handler, byte
//! operation, renderer root path, independent actor, or persistent grant.
use crate::{
    host::{self, NativeHost},
    native_consent::macos_project::{MacMetadataOwner, MetadataDescriptor},
    native_origin::allowed_main,
};
use pixh_project::{
    AccessRequest, CurrentWorkspace, EntryKind, Error, MAX_PATH_BYTES, MAX_PATH_COMPONENTS,
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tauri::{
    State, WebviewWindow,
    ipc::{InvokeBody, Request},
};

const REFUSED: &str = "native project request refused";
const UNAVAILABLE: &str = "native project unavailable";
const MAX_REVISION: u64 = 9_007_199_254_740_991;

#[derive(Clone)]
pub(crate) struct NativeProject(Option<Arc<MacMetadataOwner>>);
impl NativeProject {
    pub(crate) fn open(host: NativeHost, app_root: &Path) -> Self {
        // Retain only the existing Host clone, not CatalogActor Arc. Model
        // owner remains sole actor/lease owner and can revoke on shutdown.
        let snapshot = Arc::new(move || host.snapshot().map_err(|_| Error::Unavailable));
        Self(
            MacMetadataOwner::open(snapshot, app_root)
                .ok()
                .map(Arc::new),
        )
    }
    pub(crate) fn ready(&self) -> bool {
        self.0.as_ref().is_some_and(|owner| owner.ready())
    }
    fn owner(&self) -> Result<Arc<MacMetadataOwner>, &'static str> {
        self.0.clone().ok_or(UNAVAILABLE)
    }
    pub(crate) fn shutdown(&self) -> Result<(), &'static str> {
        if let Some(owner) = &self.0 {
            owner.shutdown().map_err(public_error)?;
        }
        Ok(())
    }
}

fn public_error(error: Error) -> &'static str {
    match error {
        Error::InvalidScope | Error::InvalidPath => REFUSED,
        Error::ScopeMismatch => "native project workspace changed; refresh",
        Error::UnsafePath => "native project path refused",
        Error::Changed => "native project folder changed; refresh",
        Error::TooLarge => "native project entry metadata too large",
        Error::TooManyEntries => "native project directory too large",
        Error::UnsupportedPlatform => "native project file preview unavailable on this platform",
        Error::NotTextFile | Error::NonText | Error::NotDirectory | Error::Unavailable => {
            UNAVAILABLE
        }
    }
}

struct Payload {
    scope: CurrentWorkspace,
    grant: Option<u64>,
    components: Vec<String>,
}
impl Payload {
    fn access(&self) -> Result<AccessRequest, &'static str> {
        Ok(AccessRequest {
            grant_id: self.grant.ok_or(REFUSED)?,
            workspace_id: self.scope.workspace_id,
            workspace_epoch: self.scope.workspace_epoch,
            expected_revision: self.scope.revision,
        })
    }
}
fn decode(value: &Value, grant: bool, path: bool) -> Result<Payload, &'static str> {
    let object = value.as_object().ok_or(REFUSED)?;
    if object.len() != 3 + usize::from(grant) + usize::from(path) {
        return Err(REFUSED);
    }
    let id = |key| {
        object
            .get(key)
            .and_then(Value::as_str)
            .and_then(host::id)
            .ok_or(REFUSED)
    };
    let revision = object
        .get("expectedRevision")
        .and_then(Value::as_u64)
        .filter(|r| *r <= MAX_REVISION)
        .ok_or(REFUSED)?;
    let scope = CurrentWorkspace {
        workspace_id: id("workspaceId")?,
        workspace_epoch: id("workspaceEpoch")?,
        revision,
    };
    let grant = if grant { Some(id("grantId")?) } else { None };
    let components = if path {
        let parts = object
            .get("components")
            .and_then(Value::as_array)
            .filter(|parts| parts.len() <= MAX_PATH_COMPONENTS)
            .ok_or(REFUSED)?;
        let mut total = parts.len().saturating_sub(1);
        let mut result = Vec::with_capacity(parts.len());
        for part in parts {
            let name = part
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 255)
                .ok_or(REFUSED)?;
            total = total
                .checked_add(name.len())
                .filter(|n| *n <= MAX_PATH_BYTES)
                .ok_or(REFUSED)?;
            result.push(name.to_owned());
        }
        result
    } else {
        Vec::new()
    };
    // Strict exact keys: count and all required fields prove no extras.
    Ok(Payload {
        scope,
        grant,
        components,
    })
}
fn request_payload(
    request: &Request<'_>,
    grant: bool,
    path: bool,
) -> Result<Payload, &'static str> {
    match request.body() {
        InvokeBody::Json(value) => decode(value, grant, path),
        _ => Err(REFUSED),
    }
}
fn descriptor(value: MetadataDescriptor) -> Result<Value, &'static str> {
    if value.can_read_text {
        return Err(REFUSED);
    }
    Ok(
        json!({"grantId":value.grant_id.to_string(),"workspaceId":value.scope.workspace_id.to_string(),"workspaceEpoch":value.scope.workspace_epoch.to_string(),"revision":value.scope.revision,"displayName":value.display_name}),
    )
}
fn origin(window: &WebviewWindow) -> Result<(), &'static str> {
    if allowed_main(window) {
        Ok(())
    } else {
        Err(REFUSED)
    }
}

#[tauri::command]
pub(crate) async fn choose_project_root(
    window: WebviewWindow,
    project: State<'_, NativeProject>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    origin(&window)?;
    let payload = request_payload(&request, false, false)?;
    let owner = project.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = owner
            .choose(&window, allowed_main, payload.scope)
            .map_err(public_error)?;
        origin(&window)?;
        match result {
            None => Ok(json!({"status":"denied"})),
            Some(value) => {
                let mut wire = descriptor(value)?;
                wire.as_object_mut()
                    .ok_or(UNAVAILABLE)?
                    .insert("status".into(), "granted".into());
                Ok(wire)
            }
        }
    })
    .await
    .map_err(|_| "native project selection outcome unknown; refresh")?
}

#[tauri::command]
pub(crate) async fn get_project_grant(
    window: WebviewWindow,
    project: State<'_, NativeProject>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    origin(&window)?;
    let payload = request_payload(&request, false, false)?;
    let owner = project.owner()?;
    tauri::async_runtime::spawn_blocking(move || {
        let value = owner.current(payload.scope).map_err(public_error)?;
        origin(&window)?;
        value.map(descriptor).unwrap_or(Ok(Value::Null))
    })
    .await
    .map_err(|_| "native project state unavailable")?
}

#[tauri::command]
pub(crate) async fn list_project_directory(
    window: WebviewWindow,
    project: State<'_, NativeProject>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    origin(&window)?;
    let payload = request_payload(&request, true, true)?;
    let access = payload.access()?;
    let owner = project.owner()?;
    tauri::async_runtime::spawn_blocking(move||{
        let value=owner.list(access,&payload.components).map_err(public_error)?;
        origin(&window)?;
        if value.entries.iter().any(|entry|entry.bytes.is_some_and(|bytes|bytes>MAX_REVISION)){return Err("native project entry metadata too large");}
        let entries=value.entries.into_iter().map(|entry|json!({"name":entry.name,"kind":match entry.kind{EntryKind::Directory=>"directory",EntryKind::File=>"file"},"bytes":entry.bytes})).collect::<Vec<_>>();
        Ok(json!({"grantId":access.grant_id.to_string(),"workspaceId":access.workspace_id.to_string(),"workspaceEpoch":access.workspace_epoch.to_string(),"revision":access.expected_revision,"entries":entries,"excluded":value.excluded}))
    }).await.map_err(|_|"native project directory unavailable")?
}

#[tauri::command]
pub(crate) async fn revoke_project_grant(
    window: WebviewWindow,
    project: State<'_, NativeProject>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    origin(&window)?;
    let payload = request_payload(&request, true, false)?;
    let access = payload.access()?;
    let owner = project.owner()?;
    tauri::async_runtime::spawn_blocking(move||{
        owner.revoke(access).map_err(public_error)?;
        origin(&window)?;
        Ok(json!({"status":"revoked","grantId":access.grant_id.to_string(),"workspaceId":access.workspace_id.to_string(),"workspaceEpoch":access.workspace_epoch.to_string(),"revision":access.expected_revision}))
    }).await.map_err(|_|"native project revoke outcome unknown; refresh")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_metadata_wire_refuses_renderer_root_and_ambiguous_fields() {
        let scope = json!({"workspaceId":"1","workspaceEpoch":"2","expectedRevision":3});
        assert!(decode(&scope, false, false).is_ok());
        let mut extra = scope.clone();
        extra["root"] = "/Users/fixture".into();
        assert!(decode(&extra, false, false).is_err());
        let mut grant = scope.clone();
        grant["grantId"] = "41".into();
        grant["components"] = json!(["Folder"]);
        assert_eq!(
            decode(&grant, true, true)
                .unwrap()
                .access()
                .unwrap()
                .grant_id,
            41
        );
        grant["components"] = json!(["a".repeat(256)]);
        assert!(decode(&grant, true, true).is_err());
        grant["components"] = json!([]);
        grant["grantId"] = "041".into();
        assert!(decode(&grant, true, true).is_err());
        let metadata = MetadataDescriptor {
            grant_id: 41,
            scope: CurrentWorkspace {
                workspace_id: 1,
                workspace_epoch: 2,
                revision: 3,
            },
            display_name: "Fixture".into(),
            can_read_text: false,
        };
        assert_eq!(
            descriptor(metadata).unwrap(),
            json!({"grantId":"41","workspaceId":"1","workspaceEpoch":"2","revision":3,"displayName":"Fixture"})
        );
    }
}
