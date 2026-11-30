//! Pathname protection for local service sockets. The caller verifies peer identity.
use std::{
    fs, io,
    os::unix::{
        fs::{MetadataExt as _, PermissionsExt as _},
        net::UnixListener,
    },
    path::Path,
};

/// Bind a fresh nonblocking socket with mode 0660 under a protected directory.
///
/// # Errors
/// Refuses relative paths, writable or symlink parents, existing paths and
/// filesystem errors. Operators must control the directory's ancestors.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    let parent = path
        .parent()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| io::Error::other("absolute socket path required"))?;
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.mode() & 0o022 != 0 {
        return Err(io::Error::other(
            "socket parent must be a protected directory",
        ));
    }
    let listener = UnixListener::bind(path)?;
    let configured = listener
        .set_nonblocking(true)
        .and_then(|()| fs::set_permissions(path, fs::Permissions::from_mode(0o660)));
    if let Err(error) = configured {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(listener)
}
