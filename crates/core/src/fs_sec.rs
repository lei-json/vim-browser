use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Builds a SQLite sidecar path (e.g. `history.sqlite3-wal`) alongside `path`.
pub fn sidecar_path(path: &Path, suffix: &str, default_name: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| default_name.into());
    name.push(suffix);
    path.with_file_name(name)
}

/// Ensures `path` exists as a directory with `0o700` permissions on Unix
/// without following a symlink at `path`.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    set_unix_mode_nofollow(path, 0o700)
}

#[cfg(unix)]
pub fn current_euid() -> Option<u32> {
    // SAFETY: `geteuid` has no preconditions and always succeeds on Unix.
    Some(unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
pub fn current_euid() -> Option<u32> {
    None
}

#[cfg(unix)]
pub fn is_trusted_unix_mode(meta: &fs::Metadata, euid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    (meta.uid() == 0 || meta.uid() == euid) && (meta.mode() & 0o022 == 0)
}

#[cfg(unix)]
pub fn is_trusted_unix_dir_mode(meta: &fs::Metadata, euid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    (meta.uid() == 0 || meta.uid() == euid)
        && (meta.mode() & 0o022 == 0 || meta.mode() & 0o1000 != 0)
}

#[cfg(unix)]
pub fn set_unix_mode_nofollow(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub fn set_unix_mode_nofollow(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn ensure_private_dir_sets_0700_and_rejects_symlinks() {
        let base = std::env::temp_dir().join(format!("browser-fs-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("nested");
        ensure_private_dir(&dir).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let link = base.join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());
        let _ = fs::remove_dir_all(&base);
    }
}
