//! Explicit anonymous-only model discovery. Native prompt, worker identity,
//! active persisted version and exact URL are all checked; no raw credential,
//! conversation or provider endpoint is returned across renderer IPC.
use super::*;
use pixh_provider::models::ModelsProbeResult;
use pixh_runtime::worker::ModelsProbeRequest;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DiscoveryPayload {
    expected_catalog_revision: u64,
    profile_id: String,
    profile_revision: u64,
    destination: String,
}

impl ModelHost {
    fn discover_models_with_decision(
        &self,
        payload: DiscoveryPayload,
        decide: impl FnOnce(ConsentText) -> Result<bool, &'static str>,
    ) -> Result<Value, &'static str> {
        if payload.destination.is_empty() || payload.destination.len() > 2048 {
            return Err(REFUSED);
        }
        let expected = payload.expected_catalog_revision;
        let version = provider_version(&payload.profile_id, payload.profile_revision)?;
        let session = self.lock()?;
        let owned = self.actor()?;
        let actor = owned.as_ref().ok_or(UNAVAILABLE)?;
        // Existing exact active-model/no-unresolved-run guard. This read does
        // not disconnect or change the saved profile.
        let model = Self::disconnect_target(actor, &session, expected, version)?;
        let worker = session.worker.as_ref().ok_or(REFUSED)?;
        if worker.summary().credential_status != CredentialStatus::Anonymous
            || worker.setup_transport().is_none()
        {
            return Err(REFUSED);
        }
        let handle = worker.handle();
        let prompt = handle
            .preview_models_probe(ModelsProbeRequest {
                catalog_revision: expected,
                profile: worker.profile_version(),
                destination: payload.destination,
            })
            .map_err(|_| REFUSED)?;
        let display = prompt.display();
        let text = if display.catalog_revision == expected
            && display.profile == worker.profile_version()
        {
            ConsentText::models_probe(display)
        } else {
            None
        };
        let decision = self.affirmative_while_open(text.ok_or(REFUSED).and_then(decide));
        let receipt = |status: &str| json!({"status":status,"catalogRevision":expected,"profileId":version.id.to_string(),"profileRevision":version.revision});
        if !matches!(decision, Ok(true)) {
            handle.dismiss_models_probe(prompt).map_err(|_| REFUSED)?;
            return decision.map(|_| receipt("denied"));
        }
        // Hold the same host session throughout the real prompt and request;
        // no other native profile or execution operation can enter.
        if Self::disconnect_target(actor, &session, expected, version).as_deref()
            != Ok(model.as_str())
            || self.require_open().is_err()
        {
            handle.dismiss_models_probe(prompt).map_err(|_| REFUSED)?;
            return Err(REFUSED);
        }
        let result = handle
            .approve_models_probe_by_host(prompt)
            .map_err(|_| UNKNOWN)?;
        if Self::disconnect_target(actor, &session, expected, version).as_deref()
            != Ok(model.as_str())
        {
            return Err(UNKNOWN);
        }
        match result {
            ModelsProbeResult::Listed(ids) => {
                let mut value = receipt("listed");
                value["modelIds"] = json!(ids.iter().map(|id| id.as_str()).collect::<Vec<_>>());
                Ok(value)
            }
            ModelsProbeResult::UnsupportedOrEmpty { http_status } => {
                let mut value = receipt("unsupported-or-empty");
                value["httpStatus"] = json!(http_status);
                Ok(value)
            }
        }
    }
}

#[tauri::command]
pub(crate) async fn discover_provider_models(
    window: WebviewWindow,
    host: State<'_, NativeHost>,
    request: Request<'_>,
) -> Result<Value, &'static str> {
    let owner = model_host(&window, &host)?;
    let payload: DiscoveryPayload = parse(
        &request,
        &[
            "expectedCatalogRevision",
            "profileId",
            "profileRevision",
            "destination",
        ],
    )?;
    tauri::async_runtime::spawn_blocking(move || {
        owner.discover_models_with_decision(payload, |text| owner.decision(&window, text))
    })
    .await
    .map_err(|_| UNKNOWN)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, sync::atomic::AtomicU64};

    #[test]
    fn host_discovery_denial_and_stale_payload_make_no_request() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let scratch = loop {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-model-discovery-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => break Scratch(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture refused: {error}"),
            }
        };
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        listen.set_nonblocking(true).unwrap();
        let address = listen.local_addr().unwrap();
        let endpoint = format!("http://{address}/chat/completions");
        let destination = format!("http://{address}/models");
        let (expected, version) = {
            let owned = host.model.actor().unwrap();
            let actor = owned.as_ref().unwrap();
            actor
                .enable_model_runtime(actor.model_runtime_setup_state().unwrap().revision)
                .unwrap();
            let snapshot = actor.provider_snapshot().unwrap();
            let created = actor
                .create_provider_profile(
                    snapshot.revision,
                    ApprovedProviderMetadata::confirmed_by_host(
                        &endpoint,
                        "fixture-model",
                        ProfileMode::Anonymous,
                    )
                    .unwrap(),
                )
                .unwrap();
            let enabled = actor
                .set_provider_profile_state(
                    created.catalog_revision,
                    created.version,
                    ProfileState::Enabled,
                )
                .unwrap();
            let mut session = host.model.lock().unwrap();
            let receipt = ModelHost::activate(
                actor,
                &mut session,
                enabled.catalog_revision,
                enabled.version,
                ActivationCredential::from_native_input(None),
                host.model.purge.clone(),
                ProfileSetupTransport::LocalLoopbackAnonymous,
            )
            .unwrap();
            (
                receipt["catalogRevision"].as_u64().unwrap(),
                provider_version(
                    receipt["profileId"].as_str().unwrap(),
                    receipt["profileRevision"].as_u64().unwrap(),
                )
                .unwrap(),
            )
        };
        let request = || DiscoveryPayload {
            expected_catalog_revision: expected,
            profile_id: version.id.to_string(),
            profile_revision: version.revision,
            destination: destination.clone(),
        };
        let before = host.model.profiles().unwrap();
        // Pure injected native decision in the test only; no claim that a
        // real OS modal was presented by this integration-test harness.
        let denied = host
            .model
            .discover_models_with_decision(request(), |_| Ok(false))
            .unwrap();
        assert_eq!(
            denied,
            json!({"status":"denied","catalogRevision":expected,"profileId":version.id.to_string(),"profileRevision":version.revision})
        );
        assert_eq!(host.model.profiles().unwrap(), before);
        let stale = DiscoveryPayload {
            expected_catalog_revision: expected - 1,
            ..request()
        };
        assert!(
            host.model
                .discover_models_with_decision(stale, |_| panic!("stale prompt"))
                .is_err()
        );
        let invalid = DiscoveryPayload {
            destination: "https://example.invalid/models".into(),
            ..request()
        };
        assert!(
            host.model
                .discover_models_with_decision(invalid, |_| panic!("wrong origin prompt"))
                .is_err()
        );
        assert!(matches!(listen.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        host.model.shutdown().unwrap();
    }
}
