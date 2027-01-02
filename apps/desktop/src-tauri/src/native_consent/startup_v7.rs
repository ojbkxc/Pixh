//! Explicit Linux startup mode choice before any WebView or actor exists.
//! This native GTK owner is not a Tauri window and has no IPC capability.
use super::{DIALOG_OPEN, Ordering};
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities, NativeV7Startup, NativeV7StartupView};
use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartupMode {
    Team,
    ProjectInitial,
}
struct DialogGuard;
impl Drop for DialogGuard {
    fn drop(&mut self) {
        DIALOG_OPEN.store(false, Ordering::Release);
    }
}
fn startup_text(view: NativeV7StartupView, allow_project: bool) -> Option<String> {
    if view.schema_version != 7
        || (!view.team_available && !(allow_project && view.project_initial_available))
    {
        return None;
    }
    let mut text = format!(
        "Choose how Pixh may open this verified local catalog.\n\nWorkspace: {} / epoch {}\nCatalog revision: {}\nStorage schema: v7 (verified predecessor backup)\n\n",
        view.scope.workspace.get(),
        view.scope.epoch.get(),
        view.revision
    );
    if view.team_available {
        text.push_str("Ordinary Team mode: compatible local conversation and team tracking, including prior ordinary-run recovery. Model and team execution remain disabled until separately approved.\n\n");
    }
    if allow_project && view.project_initial_available {
        text.push_str("Project mode: separate project-initial storage owner. Ordinary model and team-wave dispatch are unavailable in this mode. No project grant, runtime or tool execution is approved here.\n\n");
    }
    text.push_str("No schema migration, provider request or automatic replay will occur. Cancel leaves this catalog unopened. Changing mode requires an explicit new startup approval.");
    Some(text)
}
fn map_response(
    view: NativeV7StartupView,
    allow_project: bool,
    response: gtk::ResponseType,
) -> Option<StartupMode> {
    match response {
        gtk::ResponseType::Accept if view.team_available => Some(StartupMode::Team),
        gtk::ResponseType::Apply if allow_project && view.project_initial_available => {
            Some(StartupMode::ProjectInitial)
        }
        _ => None,
    }
}
fn choose_native(
    view: NativeV7StartupView,
    allow_project: bool,
) -> Result<Option<StartupMode>, io::Error> {
    use gtk::{
        ButtonsType, DialogFlags, MessageDialog, MessageType, ResponseType, Window, WindowType,
        prelude::*,
    };
    let text = startup_text(view, allow_project)
        .ok_or_else(|| io::Error::other("compatible local startup mode unavailable"))?;
    if !gtk::is_initialized_main_thread()
        || DIALOG_OPEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        return Err(io::Error::other("native startup consent unavailable"));
    }
    let _guard = DialogGuard;
    // A native-only bootstrap parent, before managed state / main WebView.
    // It is not reachable by any renderer; the local user selects a real
    // native response. Default Cancel. All close/dismiss responses deny.
    let owner = Window::new(WindowType::Toplevel);
    owner.set_title("Pixh - Local storage startup");
    owner.set_default_size(360, 100);
    owner.add(&gtk::Label::new(Some(
        "Pixh is waiting for your local storage choice.",
    )));
    let dialog = MessageDialog::new(
        Some(&owner),
        DialogFlags::MODAL | DialogFlags::DESTROY_WITH_PARENT,
        MessageType::Warning,
        ButtonsType::None,
        &text,
    );
    dialog.set_title("Pixh - Choose local storage mode");
    dialog.add_button("Cancel", ResponseType::Cancel);
    if view.team_available {
        dialog.add_button("Open ordinary Team mode", ResponseType::Accept);
    }
    if allow_project && view.project_initial_available {
        dialog.add_button("Open project mode", ResponseType::Apply);
    }
    dialog.set_default_response(ResponseType::Cancel);
    owner.show_all();
    dialog.show_all();
    dialog.present();
    // GTK3 native modal loop on the initialized UI thread; no main WebView
    // exists and no IPC operation can steal or synthesize this approval.
    let response = dialog.run();
    let selected = if owner.is_visible() {
        map_response(view, allow_project, response)
    } else {
        None
    };
    dialog.close();
    owner.close();
    Ok(selected)
}

pub(crate) fn open_startup_catalog(
    profile: HostProfile,
    ordinary: HostCapabilities,
) -> Result<CatalogActor, io::Error> {
    match CatalogActor::prepare_native_v7_startup(profile)
        .map_err(|_| io::Error::other("verified local storage startup refused"))?
    {
        NativeV7Startup::Ordinary(profile) => {
            CatalogActor::open(profile, ordinary).map_err(|e| io::Error::other(e.to_string()))
        }
        NativeV7Startup::Compatible(preview) => {
            let view = preview.view();
            let allow_project = cfg!(feature = "native-compatible-v7-project-startup");
            match choose_native(view, allow_project)? {
                Some(StartupMode::Team) => CatalogActor::open_compatible_v7(
                    (*preview)
                        .approve_team_by_host()
                        .map_err(|_| io::Error::other("local Team startup approval refused"))?,
                )
                .map_err(|_| io::Error::other("verified local Team startup refused")),
                #[cfg(feature = "native-compatible-v7-project-startup")]
                Some(StartupMode::ProjectInitial) => CatalogActor::open_project_initial_v7(
                    (*preview)
                        .approve_project_initial_by_host()
                        .map_err(|_| io::Error::other("local project startup approval refused"))?,
                )
                .map_err(|_| io::Error::other("verified local project startup refused")),
                #[cfg(not(feature = "native-compatible-v7-project-startup"))]
                Some(StartupMode::ProjectInitial) => {
                    Err(io::Error::other("local project startup unavailable"))
                }
                None => {
                    (*preview).deny();
                    Err(io::Error::other("local storage startup cancelled"))
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn view() -> NativeV7StartupView {
        NativeV7StartupView {
            scope: pixh_store::team_domain::Scope {
                workspace: pixh_core::WorkspaceId::new(7).unwrap(),
                epoch: pixh_core::WorkspaceEpoch::new(3).unwrap(),
            },
            revision: 11,
            schema_version: 7,
            team_available: true,
            project_initial_available: true,
        }
    }
    #[test]
    fn native_startup_policy_is_exact_separate_modes_and_cancel_default() {
        let mut v = view();
        let text = startup_text(v, false).unwrap();
        assert!(text.contains("Workspace: 7 / epoch 3"));
        assert!(text.contains("Catalog revision: 11"));
        assert!(text.contains("Ordinary Team mode"));
        assert!(!text.contains("Project mode:"));
        assert!(text.contains("No schema migration"));
        assert_eq!(
            map_response(v, false, gtk::ResponseType::Accept),
            Some(StartupMode::Team)
        );
        assert_eq!(map_response(v, false, gtk::ResponseType::Apply), None);
        assert_eq!(
            map_response(v, true, gtk::ResponseType::Apply),
            Some(StartupMode::ProjectInitial)
        );
        for response in [
            gtk::ResponseType::Cancel,
            gtk::ResponseType::DeleteEvent,
            gtk::ResponseType::None,
            gtk::ResponseType::Yes,
        ] {
            assert_eq!(map_response(v, true, response), None);
        }
        v.team_available = false;
        assert!(startup_text(v, false).is_none());
        assert_eq!(map_response(v, true, gtk::ResponseType::Accept), None);
        v.project_initial_available = false;
        assert!(startup_text(v, true).is_none());
        v.schema_version = 5;
        v.team_available = true;
        assert!(startup_text(v, true).is_none());
    }
}
