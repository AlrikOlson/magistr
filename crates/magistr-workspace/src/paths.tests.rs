use super::*;

#[test]
fn state_is_excluded_but_project_and_workspace_settings_remain_source() {
    for path in [
        ".git/HEAD",
        ".magistr/workspace/journal.db",
        "nested/.magistr/workspace/index.db",
        ".MAGISTR/WORKSPACE/server.lock",
    ] {
        assert!(is_owner_path(Path::new(path)), "{path}");
    }
    for path in [
        ".magistr/project.json",
        ".magistr/workspace.toml",
        ".magistr/workspace-guide.md",
        "src/workspace.rs",
    ] {
        assert!(!is_owner_path(Path::new(path)), "{path}");
    }
}

#[test]
fn test_and_doc_paths_share_canonical_classification() {
    for path in [
        "tests/a.rs",
        "Tests\\a.rs",
        "src/FooTest.java",
        "src/test_foo.py",
        "src/foo_spec.rb",
        "docs/foo.test.MD",
        "specs/api.md",
    ] {
        assert!(is_test_path(path), "{path}");
        assert!(!is_doc_path(path), "{path}");
    }
    for path in ["docs/test_guide.md", "README.md", "notes.org"] {
        assert!(!is_test_path(path), "{path}");
        assert!(is_doc_path(path), "{path}");
    }
    for path in ["src/test.rs", "testing/a.ts", "src/lib.rs"] {
        assert!(!is_test_path(path), "{path}");
        assert!(!is_doc_path(path), "{path}");
    }
}
