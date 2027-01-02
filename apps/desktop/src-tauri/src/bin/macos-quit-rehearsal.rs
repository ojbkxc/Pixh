//! App-owned native macOS menu action rehearsal only. No ordinary profile,
//! renderer IPC, global input/AX, provider, or deliberate WebKit termination.
#![cfg(target_os = "macos")]

#[path = "../host.rs"]
#[allow(dead_code)] // Link the real host, intentionally expose none of its commands.
mod host;
#[path = "../macos_menu.rs"]
mod macos_menu;
#[path = "../model_host.rs"]
#[allow(dead_code)] // Exact product owner; this private binary registers no IPC.
mod model_host;
#[path = "../native_consent.rs"]
#[allow(dead_code)] // Product type dependency only; never prompt in this fixture.
mod native_consent;
#[path = "../native_origin.rs"]
#[allow(dead_code)]
mod native_origin;
#[path = "../rehearsal_custody.rs"]
mod rehearsal_custody;

use host::NativeHost;
use objc2::{MainThreadMarker, rc::Retained, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenuItem};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

const ID: &str = "com.ojbkxc.pixh.macos-quit-rehearsal";
const ARG: &str = "--pixh-native-macos-quit-rehearsal";
const QUIT_ID: &str = "pixh-graceful-quit";
const BRANCH: &str = "refs/heads/release-candidate/core-parity-20270102-0051";

fn failure() -> io::Error {
    io::Error::other("private macOS menu rehearsal refused")
}
fn require(condition: bool) -> io::Result<()> {
    if condition { Ok(()) } else { Err(failure()) }
}
fn fixed_stage(code: u8) {
    eprintln!("PIXH_MAC_QUIT_REHEARSAL_STAGE_{code}");
}
fn fixed_fail(code: u8) {
    eprintln!("PIXH_MAC_QUIT_REHEARSAL_FAILURE_{code}");
}
fn from_native(_: &'static str) -> io::Error {
    failure()
}
fn absence(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

fn exact_scope() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    require(args.len() == 1 && args[0] == ARG)?;
    for (name, expected) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "macOS"),
        ("GITHUB_REPOSITORY", "ojbkxc/Pixh"),
        ("GITHUB_REF", BRANCH),
        ("GITHUB_EVENT_NAME", "push"),
    ] {
        require(std::env::var(name).ok().as_deref() == Some(expected))?;
    }
    #[cfg(target_arch = "x86_64")]
    let arch = "X64";
    #[cfg(target_arch = "aarch64")]
    let arch = "ARM64";
    require(std::env::var("RUNNER_ARCH").ok().as_deref() == Some(arch))
}

fn verify_initial(host: &NativeHost, profile: &Path) -> io::Result<Value> {
    let snapshot = host.snapshot_wire().map_err(from_native)?;
    require(
        snapshot["revision"] == json!(2)
            && snapshot["capabilities"]["runtime"] == json!(false)
            && !host.model.body_storage().map_err(from_native)?
            && absence(&profile.join("profile-v1/provider-profiles-v1.sqlite3")),
    )?;
    Ok(snapshot)
}

// Verify exact own AppKit menu action BEFORE calling the standard native API.
// No key posting, system-wide menu lookup, foreign process action, target
// mutation, accessibility permission or application termination selector.
fn exact_quit_item(item: &NSMenuItem, label: &str) -> bool {
    let Some(target) = item.target() else {
        return false;
    };
    let actual_label = item.title().to_string();
    let actual_key = item.keyEquivalent().to_string();
    std::ptr::eq(
        Retained::as_ptr(&target).cast::<NSMenuItem>(),
        std::ptr::from_ref(item),
    ) && item.action() == Some(sel!(customAction:))
        && actual_label == label
        && actual_key == "q"
        && item.keyEquivalentModifierMask() == NSEventModifierFlags::Command
        && item.isEnabled()
        && !item.isHidden()
        && !item.isSeparatorItem()
}

fn perform_owned_quit(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    require(app.config().identifier == ID)?;
    let window = app.get_webview_window("main").ok_or_else(failure)?;
    require(window.label() == "main" && window.is_visible()?)?;
    let menu = app.menu().ok_or_else(failure)?;
    let top = menu.items()?;
    let group = top
        .first()
        .and_then(|item| item.as_submenu())
        .ok_or_else(failure)?;
    let items = group.items()?;
    require(
        items.len() == 8
            && items[..7]
                .iter()
                .all(|item| item.as_predefined_menuitem().is_some()),
    )?;
    require(
        items
            .iter()
            .filter(|item| item.id().as_ref() == QUIT_ID)
            .count()
            == 1,
    )?;
    let item = items
        .last()
        .and_then(|item| item.as_menuitem())
        .ok_or_else(failure)?;
    require(item.id().as_ref() == QUIT_ID && item.is_enabled()?)?;
    let label = item.text()?;
    fixed_stage(31);

    let mtm = MainThreadMarker::new().ok_or_else(failure)?;
    let ns_app = NSApplication::sharedApplication(mtm);
    let ns_top = ns_app.mainMenu().ok_or_else(failure)?;
    require(usize::try_from(ns_top.numberOfItems()).ok() == Some(top.len()))?;
    let ns_group = ns_top
        .itemAtIndex(0)
        .and_then(|item| item.submenu())
        .ok_or_else(failure)?;
    require(ns_group.numberOfItems() == 8)?;
    fixed_stage(32);
    ns_group.update();
    let ns_item = ns_group.itemAtIndex(7).ok_or_else(failure)?;
    require(exact_quit_item(&ns_item, &label))?;
    fixed_stage(33);
    // Re-read exact item position and identity after validation. The standard
    // AppKit action goes solely to the verified self-target of the custom
    // menu item, not a fallback predefined terminate: item.
    let current = ns_group.itemAtIndex(7).ok_or_else(failure)?;
    require(
        Retained::as_ptr(&current) == Retained::as_ptr(&ns_item)
            && exact_quit_item(&current, &label),
    )?;
    fixed_stage(4);
    ns_group.performActionForItemAtIndex(7);
    Ok(())
}

fn rehearse() -> Result<(), Box<dyn std::error::Error>> {
    exact_scope()?;
    let scratch = rehearsal_custody::Scratch::new()?;
    let profile = scratch.root().join("app");
    let host = NativeHost::open(&profile)?;
    let expected = verify_initial(&host, &profile)?;
    let owner = host.model.clone();
    fixed_stage(1);

    let menu_events = Arc::new(AtomicUsize::new(0));
    let invoked = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let saw_requested = Arc::new(AtomicUsize::new(0));
    let saw_exit = Arc::new(AtomicUsize::new(0));
    let observed_events = menu_events.clone();
    let app = macos_menu::configure(tauri::Builder::default())
        .on_menu_event(move |_, event| {
            if event.id().as_ref() == QUIT_ID {
                observed_events.fetch_add(1, Ordering::AcqRel);
            }
        })
        .setup(move |app| {
            require(app.config().identifier == ID)?;
            app.manage(host);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Pixh Private Quit Rehearsal")
                .inner_size(800.0, 600.0)
                .incognito(true)
                .use_https_scheme(false)
                .on_navigation(native_origin::local_asset_url)
                .build()?;
            fixed_stage(2);
            Ok(())
        })
        .build(tauri::generate_context!())?;
    let ready_invoked = invoked.clone();
    let ready_failed = failed.clone();
    let requested = saw_requested.clone();
    let exiting = saw_exit.clone();
    let status = app.run_return(move |handle, event| match event {
        RunEvent::Ready => {
            fixed_stage(3);
            if ready_invoked.swap(true, Ordering::AcqRel) || perform_owned_quit(handle).is_err() {
                ready_failed.store(true, Ordering::Release);
                fixed_fail(4);
                // Failure path only. Never issue the success exit from the
                // harness: the verified native action/user event must do it.
                handle.exit(2);
            }
        }
        RunEvent::ExitRequested { code: Some(0), .. } => {
            requested.fetch_add(1, Ordering::AcqRel);
        }
        RunEvent::Exit => {
            exiting.fetch_add(1, Ordering::AcqRel);
        }
        _ => {}
    });

    // The same actual product owner closes worker and one CatalogActor
    // outside the AppKit run-loop. No renderer approval or provider enabled.
    let closed = owner.shutdown().is_ok();
    require(
        status == 0
            && closed
            && invoked.load(Ordering::Acquire)
            && !failed.load(Ordering::Acquire)
            && menu_events.load(Ordering::Acquire) == 1
            && saw_requested.load(Ordering::Acquire) == 1
            && saw_exit.load(Ordering::Acquire) == 1,
    )?;
    drop(owner);
    fixed_stage(5);
    let reopened = NativeHost::open(&profile)?;
    require(verify_initial(&reopened, &profile)? == expected)?;
    reopened.model.shutdown().map_err(from_native)?;
    drop(reopened);
    scratch.finish(fixed_stage, fixed_fail)?;
    fixed_stage(6);
    println!(
        "{}",
        json!({
            "schema":"pixh-macos-own-menu-quit-rehearsal-v1",
            "nativeMenuActionVerified":true,
            "actualMenuEventVerified":true,
            "normalRunReturnVerified":true,
            "nativeProfileReopenVerified":true,
            "ownedProfileRemoved":true,
            "physicalCmdQVerified":false,
            "ordinaryPackagedMenuVerified":false,
            "webContentProcessTerminationObserved":false,
            "externalModelRequestTested":false,
            "publicationAuthorized":false
        })
    );
    Ok(())
}

fn main() {
    if rehearse().is_err() {
        fixed_fail(33);
        std::process::exit(2);
    }
}
