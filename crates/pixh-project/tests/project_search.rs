use pixh_project::{
    Error, MAX_SEARCH_DEPTH, MAX_SEARCH_MATCHES, MAX_SEARCH_QUERY_BYTES, SearchQuery,
};

#[test]
fn search_query_validation_bounds_and_control_chars() {
    let valid = SearchQuery {
        pattern: "needle".into(),
        case_sensitive: true,
        max_matches: 10,
        max_depth: 2,
    };
    assert_eq!(valid.validate(), Ok(()));

    let depth_zero = SearchQuery {
        max_depth: 0,
        ..valid.clone()
    };
    assert_eq!(depth_zero.validate(), Ok(()));

    let max_bounds = SearchQuery {
        pattern: "a".repeat(MAX_SEARCH_QUERY_BYTES),
        max_matches: MAX_SEARCH_MATCHES,
        max_depth: MAX_SEARCH_DEPTH,
        ..valid.clone()
    };
    assert_eq!(max_bounds.validate(), Ok(()));

    for bad_pattern in ["", "line\nbreak", "has\0nul", "tab\there", "cr\rhere"] {
        assert_eq!(
            SearchQuery {
                pattern: bad_pattern.into(),
                ..valid.clone()
            }
            .validate(),
            Err(Error::InvalidPath)
        );
    }
    assert_eq!(
        SearchQuery {
            max_matches: 0,
            ..valid.clone()
        }
        .validate(),
        Err(Error::InvalidPath)
    );
    assert_eq!(
        SearchQuery {
            pattern: "a".repeat(MAX_SEARCH_QUERY_BYTES + 1),
            ..valid.clone()
        }
        .validate(),
        Err(Error::TooLarge)
    );
    assert_eq!(
        SearchQuery {
            max_matches: MAX_SEARCH_MATCHES + 1,
            ..valid.clone()
        }
        .validate(),
        Err(Error::TooLarge)
    );
    assert_eq!(
        SearchQuery {
            max_depth: MAX_SEARCH_DEPTH + 1,
            ..valid
        }
        .validate(),
        Err(Error::TooLarge)
    );
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use pixh_project::{
        AccessRequest, CurrentWorkspace, MAX_EXCERPT_BYTES, MAX_TEXT_BYTES, ProjectGrant,
    };
    use std::{
        fs,
        os::unix::fs as unix_fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-project-search-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn project(&self) -> PathBuf {
            let project = self.0.join("project");
            fs::create_dir(&project).unwrap();
            project
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    const CURRENT: CurrentWorkspace = CurrentWorkspace {
        workspace_id: 11,
        workspace_epoch: 3,
        revision: 5,
    };
    const REQUEST: AccessRequest = AccessRequest {
        grant_id: 7,
        workspace_id: 11,
        workspace_epoch: 3,
        expected_revision: 5,
    };

    fn grant(path: &Path) -> ProjectGrant {
        ProjectGrant::from_native_selection(7, CURRENT, path).unwrap()
    }

    fn query(
        pattern: &str,
        case_sensitive: bool,
        max_matches: usize,
        max_depth: usize,
    ) -> SearchQuery {
        SearchQuery {
            pattern: pattern.into(),
            case_sensitive,
            max_matches,
            max_depth,
        }
    }

    #[test]
    fn recursive_match_discovery_and_case_sensitivity() {
        let scratch = Scratch::new();
        let root = scratch.project();
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::write(root.join("README.md"), "Alpha line\nbeta ALPHA\n").unwrap();
        fs::write(root.join("src/main.rs"), "fn alpha() {}\n").unwrap();
        fs::write(
            root.join("src/nested/deep.txt"),
            "Unicode αlpha and Café café\n",
        )
        .unwrap();

        let allowed = grant(&root);

        let sensitive = allowed
            .search_text(CURRENT, REQUEST, &[], &query("Alpha", true, 10, 4))
            .unwrap();
        assert_eq!(sensitive.files_scanned, 3);
        assert_eq!(sensitive.excluded, 0);
        assert!(!sensitive.truncated);
        assert_eq!(sensitive.matches.len(), 1);
        assert_eq!(sensitive.matches[0].components, vec!["README.md"]);
        assert_eq!(sensitive.matches[0].line, 1);
        assert_eq!(sensitive.matches[0].column, 1);

        let insensitive = allowed
            .search_text(CURRENT, REQUEST, &[], &query("alpha", false, 10, 4))
            .unwrap();
        assert_eq!(insensitive.files_scanned, 3);
        assert!(!insensitive.truncated);
        assert_eq!(insensitive.matches.len(), 3);
        assert_eq!(insensitive.matches[0].components, vec!["README.md"]);
        assert_eq!(insensitive.matches[0].line, 1);
        assert_eq!(insensitive.matches[0].column, 1);
        assert_eq!(insensitive.matches[1].components, vec!["README.md"]);
        assert_eq!(insensitive.matches[1].line, 2);
        assert_eq!(insensitive.matches[1].column, 6);
        assert_eq!(insensitive.matches[2].components, vec!["src", "main.rs"]);
        assert_eq!(insensitive.matches[2].line, 1);
        assert_eq!(insensitive.matches[2].column, 4);

        let unicode = allowed
            .search_text(CURRENT, REQUEST, &["src"], &query("café", false, 10, 4))
            .unwrap();
        assert_eq!(unicode.matches.len(), 2);
        assert_eq!(
            unicode.matches[0].components,
            vec!["src", "nested", "deep.txt"]
        );
        assert_eq!(unicode.matches[0].column, 19);
        assert_eq!(unicode.matches[1].column, 24);

        // Depth 0 scans only the requested root directory, not subdirectories.
        let shallow = allowed
            .search_text(CURRENT, REQUEST, &[], &query("alpha", false, 10, 0))
            .unwrap();
        assert_eq!(shallow.files_scanned, 1);
        assert_eq!(shallow.matches.len(), 2);
    }

    #[test]
    fn skips_symlinks_binary_oversized_and_excluded_entries_without_leaking_names() {
        let scratch = Scratch::new();
        let root = scratch.project();
        let outside = scratch.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret_outside.txt"), "needle\n").unwrap();

        unix_fs::symlink(&outside, root.join("linked_dir")).unwrap();
        unix_fs::symlink(outside.join("secret_outside.txt"), root.join("linked_file")).unwrap();
        fs::hard_link(outside.join("secret_outside.txt"), root.join("hard_file")).unwrap();
        fs::write(root.join(".env"), "needle\n").unwrap();
        fs::write(root.join("secrets.json"), "needle\n").unwrap();
        fs::write(root.join("nul_bin.dat"), b"needle\0bytes").unwrap();
        fs::write(
            root.join("bad_utf8.dat"),
            [b'n', b'e', b'e', b'd', b'l', b'e', 0xff],
        )
        .unwrap();
        fs::write(root.join("huge.txt"), vec![b'a'; MAX_TEXT_BYTES + 1]).unwrap();
        fs::write(root.join("safe.txt"), "needle here\n").unwrap();

        let allowed = grant(&root);
        let report = allowed
            .search_text(CURRENT, REQUEST, &[], &query("needle", true, 20, 4))
            .unwrap();

        // linked_dir, linked_file, hard_file, .env, secrets.json, nul_bin.dat,
        // bad_utf8.dat, huge.txt => 8 excluded entries.
        assert_eq!(report.excluded, 8);
        assert!(!report.truncated);
        assert_eq!(report.matches.len(), 1);
        assert_eq!(report.matches[0].components, vec!["safe.txt"]);
        for m in &report.matches {
            let joined = m.components.join("/");
            assert!(!joined.contains("linked"));
            assert!(!joined.contains("hard_file"));
            assert!(!joined.contains("secret"));
            assert!(!joined.contains(".env"));
            assert!(!joined.contains("outside"));
        }
    }

    #[test]
    fn refuses_traversal_absolute_paths_and_scope_mismatch() {
        let scratch = Scratch::new();
        let root = scratch.project();
        fs::write(root.join("a.txt"), "match\n").unwrap();
        let allowed = grant(&root);

        for bad_root in [&[".."][..], &["/etc"][..], &["src/.."][..], &[".env"][..]] {
            assert_eq!(
                allowed.search_text(CURRENT, REQUEST, bad_root, &query("match", true, 10, 2)),
                Err(Error::InvalidPath)
            );
        }

        assert_eq!(
            allowed.search_text(
                CURRENT,
                AccessRequest {
                    expected_revision: 4,
                    ..REQUEST
                },
                &[],
                &query("match", true, 10, 2)
            ),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            allowed.search_text(
                CurrentWorkspace {
                    workspace_epoch: 9,
                    ..CURRENT
                },
                REQUEST,
                &[],
                &query("match", true, 10, 2)
            ),
            Err(Error::ScopeMismatch)
        );
        assert_eq!(
            allowed.search_text(
                CURRENT,
                AccessRequest {
                    grant_id: 99,
                    ..REQUEST
                },
                &[],
                &query("match", true, 10, 2)
            ),
            Err(Error::ScopeMismatch)
        );
    }

    #[test]
    fn truncates_at_match_cap_and_bounds_excerpts() {
        let scratch = Scratch::new();
        let root = scratch.project();
        fs::write(root.join("a.txt"), "hit one\nhit two\nhit three\n").unwrap();
        let long_line = format!("{}hit{}", "x".repeat(200), "é".repeat(120));
        fs::write(root.join("b.txt"), &long_line).unwrap();

        let allowed = grant(&root);

        let exact = allowed
            .search_text(CURRENT, REQUEST, &[], &query("hit", true, 4, 2))
            .unwrap();
        assert_eq!(exact.matches.len(), 4);
        assert!(!exact.truncated);
        assert!(exact.matches[3].excerpt.len() <= MAX_EXCERPT_BYTES);
        assert!(exact.matches[3].excerpt.contains("hit"));

        let capped = allowed
            .search_text(CURRENT, REQUEST, &[], &query("hit", true, 2, 2))
            .unwrap();
        assert_eq!(capped.matches.len(), 2);
        assert!(capped.truncated);
        assert_eq!(capped.matches[0].line, 1);
        assert_eq!(capped.matches[1].line, 2);
    }
}
