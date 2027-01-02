//! Mac WKWebView renderer-death policy for the ordinary native workbench.
//! The pinned WebKit/Wry callback does not reload by default. Never reload
//! into a renderer with unresolved native consent or model dispatch state.
//! Close through the existing Tauri run_return owner instead; the user may
//! reopen the durable workspace and inspect actual prior outcomes.

const RENDERER_EXIT_CODE: i32 = 1;

fn exact_main_owner(
    webview: &str,
    window: &str,
    registered: &str,
    observed_content_view: usize,
    registered_content_view: usize,
) -> bool {
    webview == "main"
        && window == "main"
        && registered == "main"
        && observed_content_view != 0
        && observed_content_view == registered_content_view
}

fn close_owned_renderer(
    owned: bool,
    begin_shutdown: impl FnOnce() -> bool,
    request_exit: impl FnOnce(i32),
) {
    if owned && begin_shutdown() {
        request_exit(RENDERER_EXIT_CODE);
    }
}

#[cfg(all(
    target_os = "macos",
    feature = "native-model-runtime",
    not(feature = "native-smoke")
))]
pub(crate) fn configure<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    use crate::host::NativeHost;
    use tauri::Manager;

    builder.on_web_content_process_terminate(|webview| {
        // The Tauri manager delivers this callback for its internally
        // registered webview. Check both labels and exact AppKit content-view
        // identity against the managed main WebviewWindow. No calls to the
        // failed renderer, no URL assumption, no native pointer dereference.
        if webview.label() != "main" {
            return;
        }
        let window = webview.window();
        if window.label() != "main" {
            return;
        }
        let app = webview.app_handle();
        let Some(registered) = app.get_webview_window("main") else {
            return;
        };
        let observed = window.ns_view().map_or(0, |ptr| ptr.addr());
        let expected = registered.ns_view().map_or(0, |ptr| ptr.addr());
        let owned = exact_main_owner(
            webview.label(),
            window.label(),
            registered.label(),
            observed,
            expected,
        );
        if !owned {
            return;
        }
        let Some(host) = app.try_state::<NativeHost>() else {
            return;
        };
        close_owned_renderer(
            owned,
            || host.model.begin_shutdown(),
            |status| {
                // Keep the diagnostic fixed; don't disclose app/window or
                // user data. This is a shutdown request, not a success claim.
                eprintln!("Pixh main WebView terminated; requesting checked shutdown");
                app.exit(status);
            },
        );
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn renderer_closure_requires_exact_main_native_owner() {
        assert!(exact_main_owner("main", "main", "main", 17, 17));
        for (view, window, registered, observed, expected) in [
            ("other", "main", "main", 17, 17),
            ("main", "other", "main", 17, 17),
            ("main", "main", "other", 17, 17),
            ("main", "main", "main", 0, 0),
            ("main", "main", "main", 17, 18),
            ("main", "main", "main", 17, 0),
        ] {
            assert!(!exact_main_owner(
                view, window, registered, observed, expected
            ));
        }
    }

    #[test]
    fn close_mark_is_first_and_duplicate_or_foreign_event_does_not_exit() {
        let closed = Cell::new(false);
        let exit = Cell::new(None);
        close_owned_renderer(
            false,
            || panic!("wrong owner touched session"),
            |_| panic!("wrong owner exited"),
        );
        close_owned_renderer(
            true,
            || !closed.replace(true),
            |status| {
                assert!(closed.get());
                exit.set(Some(status));
            },
        );
        assert_eq!(exit.get(), Some(RENDERER_EXIT_CODE));
        close_owned_renderer(
            true,
            || !closed.replace(true),
            |_| panic!("duplicate exited"),
        );
    }

    #[test]
    fn source_policy_uses_appkit_handle_and_no_reload_or_synchronous_join() {
        // Source contract only: the actual Mac WKWebView callback is not
        // invoked by this unit test.
        let source = include_str!("macos_renderer.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for required in [
            "on_web_content_process_terminate",
            "window.ns_view()",
            "registered.ns_view()",
            "app.get_webview_window(\"main\")",
            "host.model.begin_shutdown()",
            "app.exit(status)",
        ] {
            assert!(source.contains(required));
        }
        for forbidden in [
            ".reload(",
            ".eval(",
            ".join(",
            ".shutdown(",
            "std::process::exit(",
        ] {
            assert!(!source.contains(forbidden));
        }
    }
}
