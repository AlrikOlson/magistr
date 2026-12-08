use super::super::WatchMode;
use super::*;

#[test]
fn explicit_network_override_controls_journaling_and_auto_watching() {
    let forced = NetworkDetection::detect(Path::new("/local"), Some("1"));
    assert!(forced.network_fs);
    assert_eq!(forced.method, "env-override");
    assert_eq!(forced.journal_mode(), "TRUNCATE");
    assert_eq!(
        WatchMode::Auto.effective(forced.network_fs),
        WatchMode::Poll
    );
    let local = NetworkDetection::detect(Path::new("//server/share"), Some("0"));
    assert!(!local.network_fs);
    assert_eq!(local.journal_mode(), "WAL");
    assert_eq!(WatchMode::Auto.effective(false), WatchMode::Native);
    assert_eq!(WatchMode::Native.effective(true), WatchMode::Native);
    assert_eq!(WatchMode::Off.effective(true), WatchMode::Off);
}

#[test]
fn unc_paths_and_invalid_override_are_detected() {
    for path in ["//server/share", "\\\\server\\share"] {
        let detected = NetworkDetection::detect(Path::new(path), Some("yes"));
        assert!(detected.network_fs);
        assert_eq!(detected.method, "unc-path");
    }
}

#[test]
fn extended_length_share_paths_are_detected() {
    for path in [
        r"\\?\UNC\server\share\project",
        r"\\?\unc\server\share",
        r"\\.\UNC\server\share",
        r"\\wsl.localhost\Ubuntu\home\dev\project",
    ] {
        let detected = NetworkDetection::detect(Path::new(path), None);
        assert!(detected.network_fs, "{path}");
        assert_eq!(detected.method, "unc-path", "{path}");
    }
}

#[test]
fn extended_length_local_paths_are_not_shares() {
    // `std::fs::canonicalize` returns the `\\?\D:\` form for every local
    // Windows path, and the workspace owner detects on that canonical root.
    for path in [
        r"\\?\D:\Code\project",
        r"\\?\c:\Users\dev\project",
        r"\\?\Volume{b75e2c83-0000-0000-0000-602f00000000}\project",
        r"\\.\D:\Code\project",
        r"D:\Code\project",
        "D:/Code/project",
        "/home/dev/project",
        "relative/project",
    ] {
        assert!(!NetworkDetection::names_share(path), "{path}");
    }
}

#[cfg(windows)]
#[test]
fn canonical_local_root_matches_its_drive_letter_spelling() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let typed = dir.path();
    let canonical = typed.canonicalize().expect("canonical root");
    assert!(
        canonical.as_os_str().to_string_lossy().starts_with(r"\\?\"),
        "canonical Windows roots use the extended-length form"
    );
    for root in [typed, canonical.as_path()] {
        let detected = NetworkDetection::detect(root, None);
        assert!(!detected.network_fs, "{}", root.display());
        assert_eq!(detected.method, "default-local", "{}", root.display());
        assert_eq!(detected.journal_mode(), "WAL", "{}", root.display());
    }
}

#[test]
fn longest_component_mount_wins_and_proc_escapes_are_decoded() {
    let mounts = "disk / ext4 rw 0 0\nserver /work nfs4 rw 0 0\nlocal /work/local ext4 rw 0 0\ncloud /with\\040space fuse.s3fs rw 0 0\n";
    let network = NetworkDetection::from_mounts(Path::new("/work/project"), mounts).unwrap();
    assert!(network.network_fs);
    assert_eq!(network.fstype.as_deref(), Some("nfs4"));
    assert!(
        !NetworkDetection::from_mounts(Path::new("/work/local/app"), mounts)
            .unwrap()
            .network_fs
    );
    assert!(
        !NetworkDetection::from_mounts(Path::new("/workspace/app"), mounts)
            .unwrap()
            .network_fs
    );
    assert!(
        NetworkDetection::from_mounts(Path::new("/with space/app"), mounts)
            .unwrap()
            .network_fs
    );
}
