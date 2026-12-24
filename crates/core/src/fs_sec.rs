use std::fs;
use std::io;
use std::path::Path;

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
