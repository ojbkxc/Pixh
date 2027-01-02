//! Same Pixh executable, explicit local maintenance invocation only.
//! No ordinary NativeHost, WebView, invoke handler, runtime, provider,
//! project grant or restore of a historical execution authority.
use gtk::{
    ButtonsType, DialogFlags, MessageDialog, MessageType, ResponseType, Window, WindowType,
    prelude::*,
};
use pixh_host::HostProfile;
use pixh_store::{ProjectRecoveryCandidate, ProjectRecoveryPreview, ProjectRecoveryStage};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
use tauri::Manager;

fn stage_name(stage: ProjectRecoveryStage) -> &'static str {
    match stage {
        ProjectRecoveryStage::Queued => "Queued / never armed",
        ProjectRecoveryStage::InitialArmedUnsettled => "Initial request armed / unsettled",
        ProjectRecoveryStage::ToolRequestRecorded => "Model tool request recorded",
        ProjectRecoveryStage::LocalReadAdmitted => "Local read admitted",
        ProjectRecoveryStage::LocalResultRecorded => "Local result recorded",
        ProjectRecoveryStage::DisclosureArmed => "Disclosure armed / unsettled",
    }
}

fn candidate_text(view: ProjectRecoveryCandidate) -> String {
    let fence = view
        .fence
        .map_or_else(|| "none (never armed)".into(), |id| id.get().to_string());
    let consequence = if view.remote_outcome_unknown() {
        "The provider may already have executed or charged for a request. Its outcome is unknown. This will close only the local interrupted record; it cannot cancel a remote request, undo disclosure, confirm success, refund a charge, or retrieve a result."
    } else {
        "The durable record was queued but never armed for dispatch. This will close only that local queue entry."
    };
    format!(
        "Review this interrupted project task.\n\nWorkspace: {} / epoch {} / revision {}\nTask: {}\nRun: {} / fence {}\nRecorded stage: {}\nLocal cancel requested: {}\nGrant revocation observed: {}\n\n{consequence}\n\nNo project files will be read, no provider will be contacted, no credentials will be opened, and no task will be retried or resumed. Cancel leaves this record unchanged.",
        view.scope.workspace.get(),
        view.scope.epoch.get(),
        view.revision,
        view.task.get(),
        view.key.run.get(),
        fence,
        stage_name(view.stage),
        view.cancel_requested,
        view.revocation_observed
    )
}

fn review(title: &str, text: &str, affirmative: Option<&str>) -> Result<bool, ()> {
    if !gtk::is_initialized_main_thread() {
        return Err(());
    }
    // A single native bootstrap parent; no managed WebView or renderer.
    let owner = Window::new(WindowType::Toplevel);
    owner.set_title("Pixh - Project history maintenance");
    owner.set_default_size(360, 100);
    owner.add(&gtk::Label::new(Some(
        "Pixh is reviewing local interrupted project records.",
    )));
    let dialog = MessageDialog::new(
        Some(&owner),
        DialogFlags::MODAL | DialogFlags::DESTROY_WITH_PARENT,
        MessageType::Warning,
        ButtonsType::None,
        text,
    );
    dialog.set_title(title);
    dialog.add_button(
        if affirmative.is_some() {
            "Cancel"
        } else {
            "Close"
        },
        ResponseType::Cancel,
    );
    if let Some(label) = affirmative {
        dialog.add_button(label, ResponseType::Accept);
    }
    dialog.set_default_response(ResponseType::Cancel);
    owner.show_all();
    dialog.show_all();
    dialog.present();
    let response = dialog.run();
    let accepted = affirmative.is_some() && owner.is_visible() && response == ResponseType::Accept;
    dialog.close();
    owner.close();
    Ok(accepted)
}

#[derive(Debug, Eq, PartialEq)]
struct RecoverySummary {
    closed: usize,
    complete: bool,
}

fn recover_existing(app_root: &Path) -> Result<RecoverySummary, ()> {
    // The existing-only lease never prepares a missing root, profile or
    // lock. The C1 preview verifies the existing catalog and predecessor.
    let profile = HostProfile::open_existing(app_root).map_err(|_| ())?;
    let preview = ProjectRecoveryPreview::open(profile).map_err(|_| ())?;
    let scope = preview.scope();
    let count = preview.candidates().len();
    let text = format!(
        "Open local project history maintenance?\n\nWorkspace: {} / epoch {} / revision {}\nInterrupted project records: {count}\n\nOnly exact already-recorded interrupted project tasks may be reviewed individually. Armed remote outcomes may be unknown, including execution or charges. No model request, tool operation, credential access or new execution is authorized. No ordinary Pixh window will open in this mode. Cancel leaves the catalog unchanged.",
        scope.workspace.get(),
        scope.epoch.get(),
        preview.revision()
    );
    if !review(
        "Pixh - Review interrupted project history",
        &text,
        Some("Review local records"),
    )? {
        return Ok(RecoverySummary {
            closed: 0,
            complete: false,
        });
    }
    let mut session = preview.open_after_native_review().map_err(|_| ())?;
    let mut closed = 0usize;
    loop {
        // Re-read the exact still-retained cohort and current revision.
        let candidates = session.candidates().map_err(|_| ())?;
        let Some(view) = candidates.first().copied() else {
            session.finish().map_err(|_| ())?;
            return Ok(RecoverySummary {
                closed,
                complete: true,
            });
        };
        let pending = session
            .preview_close(view.key, view.task, view.revision)
            .map_err(|_| ())?;
        if pending.view() != view {
            return Err(());
        }
        let text = candidate_text(view);
        if !review(
            "Pixh - Close this interrupted local record",
            &text,
            Some("Close this local record only"),
        )? {
            pending.deny();
            // The sole writer and lease drop before the summary dialog.
            drop(session);
            return Ok(RecoverySummary {
                closed,
                complete: false,
            });
        }
        let receipt = session
            .commit_close(pending.approve_by_native())
            .map_err(|_| ())?;
        if receipt.scope != view.scope
            || receipt.task != view.task
            || receipt.key != view.key
            || receipt.fence != view.fence
            || view.revision.checked_add(1) != Some(receipt.revision)
            || receipt.remote_outcome_unknown != view.remote_outcome_unknown()
        {
            return Err(());
        }
        closed = closed.checked_add(1).ok_or(())?;
    }
}

/// Dedicated no-handler/no-window application path, using the same OS app
/// directory resolver and existing profile identity. Only clean exit after
/// the maintenance owner and lease have been dropped; never auto-reopen.
pub(crate) fn run_entry(context: tauri::Context<tauri::Wry>) -> ! {
    if !context.config().app.windows.is_empty() {
        std::process::exit(1);
    }
    let done = Arc::new(AtomicU8::new(0));
    let completed = done.clone();
    let app = match tauri::Builder::default().setup(move |app| {
        let result = if app.webview_windows().is_empty() {
            app.path().app_local_data_dir().map_err(|_| ()).and_then(|path| recover_existing(&path))
        } else {
            Err(())
        };
        // All success/partial/failure returns above already dropped the
        // sole writer and lease; no normal Host state was ever installed.
        let (code, summary) = match result {
            Ok(result) if result.complete => (0, format!("Closed {} reviewed local records. Any armed remote outcome remains unknown. This maintenance invocation is finished. Start Pixh again explicitly to choose normal project mode.", result.closed)),
            Ok(result) => (0, format!("Closed {} reviewed local records before maintenance was cancelled. Unreviewed records remain unchanged. No request will be replayed. Exit now; you may explicitly run maintenance again when ready.", result.closed)),
            Err(()) => (1, "Project history maintenance was refused or its last closure could not be verified. Do not retry an uncertain request. No ordinary Pixh window will open. Exit and explicitly review the existing history again when ready.".to_owned()),
        };
        let shown = review("Pixh - Project history maintenance ended", &summary, None).is_ok();
        let code = if shown { code } else { 1 };
        completed.store((code + 1) as u8, Ordering::Release);
        app.exit(code);
        Ok(())
    }).build(context) {
        Ok(app) => app,
        Err(_) => std::process::exit(1),
    };
    let code = app.run_return(|_, _| {});
    let observed = done.load(Ordering::Acquire);
    std::process::exit(if observed != 0 && i32::from(observed) == code + 1 {
        code
    } else {
        1
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixh_core::{DispatchFence, RunId, RunKey, WorkspaceEpoch, WorkspaceId};
    use pixh_team::{Scope, TaskId};
    #[test]
    fn exact_recovery_warning_distinguishes_never_armed_and_remote_unknown() {
        let scope = Scope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(2).unwrap(),
        };
        let mut view = ProjectRecoveryCandidate {
            scope,
            task: TaskId::new(3).unwrap(),
            key: RunKey {
                workspace: scope.workspace,
                epoch: scope.epoch,
                run: RunId::new(4).unwrap(),
            },
            fence: None,
            revision: 5,
            stage: ProjectRecoveryStage::Queued,
            cancel_requested: false,
            revocation_observed: false,
        };
        let queued = candidate_text(view);
        assert!(queued.contains("never armed for dispatch"));
        assert!(!queued.contains("may already have executed"));
        for stage in [
            ProjectRecoveryStage::InitialArmedUnsettled,
            ProjectRecoveryStage::ToolRequestRecorded,
            ProjectRecoveryStage::LocalReadAdmitted,
            ProjectRecoveryStage::LocalResultRecorded,
            ProjectRecoveryStage::DisclosureArmed,
        ] {
            view.stage = stage;
            view.fence = DispatchFence::from_persisted(6);
            let text = candidate_text(view);
            assert!(text.contains("Workspace: 1 / epoch 2 / revision 5"));
            assert!(text.contains("Run: 4 / fence 6"));
            assert!(text.contains("may already have executed or charged"));
            assert!(text.contains("cannot cancel a remote request"));
            assert!(text.contains("No project files will be read"));
            assert!(text.contains("Cancel leaves this record unchanged"));
        }
    }
}
