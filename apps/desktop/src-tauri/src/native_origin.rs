//! Shared exact embedded-local origin policy. No network origin allowed.
use tauri::WebviewWindow;

pub(crate) fn local_asset_url(url: &tauri::Url) -> bool {
    local_asset_url_for(url, cfg!(windows))
}

fn local_asset_url_for(url: &tauri::Url, windows: bool) -> bool {
    // Tauri 2.12.1 custom protocol is http://tauri.localhost on Windows
    // when use_https_scheme is false, and tauri://localhost on macOS/Linux.
    // Never accept the other platform's origin or ordinary network hosts.
    let local_origin = if windows {
        matches!(
            (url.scheme(), url.host_str()),
            ("http", Some("tauri.localhost"))
        )
    } else {
        matches!((url.scheme(), url.host_str()), ("tauri", Some("localhost")))
    };
    local_origin
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        // Tauri ignores index.html when building its initial app URL.
        // url::Url preserves the empty path for the non-special tauri
        // scheme, whereas Windows' HTTP root parses as "/".
        && (matches!(url.path(), "/" | "/index.html") || (!windows && url.path().is_empty()))
        && url.query().is_none()
}

pub(crate) fn allowed_main(window: &WebviewWindow) -> bool {
    window.label() == "main" && window.url().is_ok_and(|url| local_asset_url(&url))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_embedded_main_asset_navigation_permitted() {
        for (url, windows) in [
            ("tauri://localhost", false),
            ("tauri://localhost/", false),
            ("http://tauri.localhost", true),
            ("tauri://localhost/index.html", false),
            ("http://tauri.localhost/index.html#team", true),
        ] {
            let url = tauri::Url::parse(url).unwrap();
            assert!(local_asset_url_for(&url, windows));
            assert!(!local_asset_url_for(&url, !windows));
        }
        for url in [
            "https://example.com/",
            "https://tauri.localhost/",
            "http://127.0.0.1/",
            "http://tauri.localhost:1234/",
            "http://tauri.localhost/other",
            "http://tauri.localhost/?remote=1",
            "http://tauri.localhost.example.com/",
            "http://other@tauri.localhost/",
            "tauri://localhost?remote=1",
            "tauri://localhost:1234",
            "tauri://other@localhost",
            "tauri://localhost.example.com",
            "tauri://localhost/other",
            "tauri://otherhost",
        ] {
            let url = tauri::Url::parse(url).unwrap();
            assert!(!local_asset_url_for(&url, true));
            assert!(!local_asset_url_for(&url, false));
        }
    }
}
