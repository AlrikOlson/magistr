use std::path::Path;

use serde::{Deserialize, Serialize};

/// Network-filesystem detection with explicit provenance and fallback limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkDetection {
    pub network_fs: bool,
    pub method: String,
    pub fstype: Option<String>,
}

impl NetworkDetection {
    /// `override_value` is the caller-supplied MAGISTR_WORKSPACE_NETWORK_FS value.
    /// Only "1" and "0" override detection. macOS mount types currently fall
    /// back to local; operators can force network mode with the override.
    ///
    /// The answer depends on where the root lives, never on how its path is
    /// spelled: a canonical Windows root and the drive-letter path the user
    /// typed describe the same volume and get the same answer.
    #[must_use]
    pub fn detect(root: &Path, override_value: Option<&str>) -> Self {
        match override_value {
            Some("1") => return Self::new(true, "env-override", None),
            Some("0") => return Self::new(false, "env-override", None),
            _ => {}
        }
        if Self::names_share(&root.as_os_str().to_string_lossy()) {
            return Self::new(true, "unc-path", None);
        }
        #[cfg(windows)]
        if Self::on_remote_drive(root) {
            return Self::new(true, "drive-type", None);
        }
        std::fs::read_to_string("/proc/mounts")
            .ok()
            .and_then(|mounts| Self::from_mounts(root, &mounts))
            .unwrap_or_else(|| Self::new(false, "default-local", None))
    }

    #[must_use]
    pub fn journal_mode(&self) -> &'static str {
        if self.network_fs { "TRUNCATE" } else { "WAL" }
    }

    /// Whether the spelling itself names a network share. Two leading
    /// separators start a share path, except in Windows' extended-length
    /// (`\\?\`) and device (`\\.\`) forms, which name a share only when
    /// `UNC` follows. Canonicalizing any local Windows path yields the
    /// extended-length form, so that form alone says nothing about a share.
    fn names_share(path: &str) -> bool {
        let separator = |c: char| c == '\\' || c == '/';
        let Some(rest) = path
            .strip_prefix(separator)
            .and_then(|rest| rest.strip_prefix(separator))
        else {
            return false;
        };
        let Some(device_path) = rest
            .strip_prefix(['?', '.'])
            .and_then(|rest| rest.strip_prefix(separator))
        else {
            return true;
        };
        device_path
            .split(separator)
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case("UNC"))
    }

    /// Whether the root's drive letter is mapped to a network share. A path
    /// without a drive letter is resolved against the current directory
    /// first, without touching the filesystem.
    #[cfg(windows)]
    fn on_remote_drive(root: &Path) -> bool {
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

        /// `DRIVE_REMOTE` from `fileapi.h`.
        const DRIVE_REMOTE: u32 = 4;

        let absolute = std::path::absolute(root).unwrap_or_else(|_| root.to_owned());
        let Some(Component::Prefix(prefix)) = absolute.components().next() else {
            return false;
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            return false;
        };
        let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: `drive` is a NUL-terminated UTF-16 string that outlives the call.
        unsafe { GetDriveTypeW(drive.as_ptr()) == DRIVE_REMOTE }
    }

    fn new(network_fs: bool, method: &str, fstype: Option<String>) -> Self {
        Self {
            network_fs,
            method: method.into(),
            fstype,
        }
    }

    fn from_mounts(root: &Path, mounts: &str) -> Option<Self> {
        mounts
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                fields.next()?;
                let mount = fields
                    .next()?
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\012", "\n")
                    .replace("\\134", "\\");
                let fstype = fields.next()?;
                root.starts_with(&mount).then_some((mount.len(), fstype))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, fstype)| {
                Self::new(
                    matches!(
                        fstype,
                        "nfs"
                            | "nfs4"
                            | "cifs"
                            | "smbfs"
                            | "smb3"
                            | "sshfs"
                            | "9p"
                            | "afs"
                            | "ncpfs"
                    ) || fstype.starts_with("fuse."),
                    "proc-mounts",
                    Some(fstype.into()),
                )
            })
    }
}

#[cfg(test)]
#[path = "network_detection.tests.rs"]
mod tests;
