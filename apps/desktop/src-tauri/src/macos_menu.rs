//! Own-app menu workaround for the pinned macOS Tao/Tauri termination path.
//! AppKit's predefined Quit bypasses a Tauri ExitRequested callback. Use
//! Tauri's documented request_exit path for the ordinary application menu
//! and Cmd+Q, so the existing run_return owner performs shutdown afterward.
//! Dock Quit, logout, force quit and OS termination are not intercepted.

const QUIT_ID: &str = "pixh-graceful-quit";
const QUIT_ACCELERATOR: &str = "Cmd+Q";
const DEFAULT_APP_ITEM_COUNT: usize = 8;

fn is_quit_event(id: &str) -> bool {
    id == QUIT_ID
}

fn quit_slot(app_menu_matches: bool, predefined_items: &[bool], label: &str) -> Option<usize> {
    // Tauri 2.12.1 Menu::default on macOS: About, separator, Services,
    // separator, Hide, Hide Others, separator, Quit. Do not replace a
    // different menu item if a future dependency changes this layout.
    (app_menu_matches
        && predefined_items.len() == DEFAULT_APP_ITEM_COUNT
        && predefined_items.iter().all(|item| *item)
        && (label == "Quit"
            || label
                .strip_prefix("Quit ")
                .is_some_and(|name| !name.is_empty())))
    .then_some(DEFAULT_APP_ITEM_COUNT - 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fallback {
    Original,
    RebuildDefault,
}

/// The menu here is still only a candidate; Tauri has not installed it.
/// Failed inspection must leave the original intact. Once mutation has
/// started, do not return a potentially half-edited menu: reconstruct a
/// fresh default. No fallback claims the graceful shortcut was installed.
fn patch_or_default<T, E>(
    original: T,
    edit: impl FnOnce(&T, &mut bool) -> Result<(), E>,
    rebuild: impl FnOnce() -> Result<T, E>,
    notice: impl FnOnce(Fallback),
) -> Result<T, E> {
    let mut mutation_started = false;
    match edit(&original, &mut mutation_started) {
        Ok(()) => Ok(original),
        Err(_) if mutation_started => {
            notice(Fallback::RebuildDefault);
            drop(original);
            rebuild()
        }
        Err(_) => {
            notice(Fallback::Original);
            Ok(original)
        }
    }
}

#[cfg(all(
    target_os = "macos",
    feature = "native-model-runtime",
    not(feature = "native-smoke")
))]
pub(crate) fn configure<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    use tauri::menu::{Menu, MenuItem};

    fn layout_changed() -> tauri::Error {
        std::io::Error::other("Pixh native Quit menu layout unavailable").into()
    }

    builder
        .menu(|app| {
            // Keep Apple's ordinary default Application/File/Edit/View/
            // Window/Help menus, including native Window and Help roles.
            let menu = Menu::default(app)?;
            patch_or_default(
                menu,
                |menu, mutation_started| {
                    let menus = menu.items()?;
                    let app_menu = menus
                        .first()
                        .and_then(|item| item.as_submenu())
                        .ok_or_else(layout_changed)?;
                    let items = app_menu.items()?;
                    let existing = items
                        .last()
                        .and_then(|item| item.as_predefined_menuitem())
                        .ok_or_else(layout_changed)?;
                    // Reuse Muda's exact standard Quit label, including app name.
                    let label = existing.text()?;
                    let predefined: Vec<_> = items
                        .iter()
                        .map(|item| item.as_predefined_menuitem().is_some())
                        .collect();
                    let index = quit_slot(
                        app_menu.text()?.as_str() == app.package_info().name.as_str(),
                        &predefined,
                        &label,
                    )
                    .ok_or_else(layout_changed)?;
                    let quit =
                        MenuItem::with_id(app, QUIT_ID, label, true, Some(QUIT_ACCELERATOR))?;
                    *mutation_started = true;
                    app_menu.remove(existing)?;
                    app_menu.insert(&quit, index)?;

                    // Confirm no other application-menu item changed and no
                    // predefined Quit remains at the replaced position.
                    let updated = app_menu.items()?;
                    if updated.len() != items.len()
                        || !updated[..index]
                            .iter()
                            .zip(&items[..index])
                            .all(|(left, right)| left.id() == right.id())
                        || updated[index].id() != quit.id()
                        || updated[index].as_predefined_menuitem().is_some()
                    {
                        return Err(layout_changed());
                    }
                    Ok(())
                },
                || Menu::default(app),
                |fallback| match fallback {
                    Fallback::Original => eprintln!(
                        "Pixh graceful Quit menu unavailable; standard macOS menu retained"
                    ),
                    Fallback::RebuildDefault => eprintln!(
                        "Pixh graceful Quit menu edit failed; rebuilding standard macOS menu"
                    ),
                },
            )
        })
        .on_menu_event(|app, event| {
            if is_quit_event(event.id().as_ref()) {
                // No model worker/actor lock or join on the native UI
                // thread; the ordinary run_return cleanup remains sole owner.
                app.exit(0);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_menu_slot_is_exact_and_preserves_other_items() {
        let defaults = [true; DEFAULT_APP_ITEM_COUNT];
        assert_eq!(quit_slot(true, &defaults, "Quit Pixh"), Some(7));
        assert_eq!(quit_slot(true, &defaults, "Quit"), Some(7));
        assert_eq!(quit_slot(false, &defaults, "Quit Pixh"), None);
        assert_eq!(quit_slot(true, &defaults[..7], "Quit Pixh"), None);
        let mut changed = defaults;
        changed[0] = false;
        assert_eq!(quit_slot(true, &changed, "Quit Pixh"), None);
        changed = defaults;
        changed[7] = false;
        assert_eq!(quit_slot(true, &changed, "Quit Pixh"), None);
        for label in ["", "Quit ", "Close Window", "Exit", "About Pixh"] {
            assert_eq!(quit_slot(true, &defaults, label), None);
        }
    }

    #[test]
    fn fallback_preserves_original_or_rebuilds_when_mutation_may_have_started() {
        use std::cell::RefCell;
        let original = || RefCell::new(vec!["About", "Quit"]);
        let notices = RefCell::new(Vec::new());
        let rebuilds = std::cell::Cell::new(0);
        let rebuild = || {
            rebuilds.set(rebuilds.get() + 1);
            Ok::<_, &str>(original())
        };
        let notify = |fallback| notices.borrow_mut().push(fallback);
        let original_on_mismatch = patch_or_default(
            original(),
            |_, _| Err("unknown locale or menu layout"),
            rebuild,
            notify,
        )
        .unwrap();
        assert_eq!(*original_on_mismatch.borrow(), ["About", "Quit"]);
        assert_eq!(rebuilds.get(), 0);
        let fresh_on_remove_failure = patch_or_default(
            original(),
            |menu, started| {
                *started = true;
                menu.borrow_mut().pop();
                Err("remove may have partially succeeded")
            },
            rebuild,
            notify,
        )
        .unwrap();
        assert_eq!(*fresh_on_remove_failure.borrow(), ["About", "Quit"]);
        assert_eq!(rebuilds.get(), 1);
        let fresh_on_verification_failure = patch_or_default(
            original(),
            |menu, started| {
                *started = true;
                menu.borrow_mut()[1] = "wrong";
                Err("post-edit verification failed")
            },
            rebuild,
            notify,
        )
        .unwrap();
        assert_eq!(*fresh_on_verification_failure.borrow(), ["About", "Quit"]);
        assert_eq!(rebuilds.get(), 2);
        let success = patch_or_default(
            original(),
            |menu, started| {
                *started = true;
                menu.borrow_mut()[1] = "graceful";
                Ok(())
            },
            rebuild,
            notify,
        )
        .unwrap();
        assert_eq!(*success.borrow(), ["About", "graceful"]);
        assert_eq!(rebuilds.get(), 2);
        assert_eq!(
            *notices.borrow(),
            [
                Fallback::Original,
                Fallback::RebuildDefault,
                Fallback::RebuildDefault
            ]
        );
        let unavailable = patch_or_default(
            original(),
            |_, started| {
                *started = true;
                Err("edit failed")
            },
            || Err("default menu also failed"),
            notify,
        );
        assert_eq!(unavailable, Err("default menu also failed"));
    }

    #[test]
    fn exact_native_quit_menu_event_and_standard_accelerator() {
        assert!(is_quit_event(QUIT_ID));
        for id in ["quit", "pixh-graceful-quit-other", "settings", ""] {
            assert!(!is_quit_event(id));
        }
        assert_eq!(QUIT_ACCELERATOR, "Cmd+Q");
        // Source contract only; real NSMenu and Cmd+Q require a Mac.
        let source = include_str!("macos_menu.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert!(source.contains("Menu::default(app)?"));
        assert!(source.contains("app_menu.remove(existing)?"));
        assert!(source.contains("app_menu.insert(&quit, index)?"));
        assert!(source.contains("app.exit(0);"));
        assert!(!source.contains("std::process::exit("));
    }
}
