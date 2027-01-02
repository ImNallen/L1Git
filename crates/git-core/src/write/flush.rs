//! Orders writes so that a power cut keeps discarded work.
//!
//! On macOS, `fsync` only hands data to the drive, which can still write it in
//! any order. `F_BARRIERFSYNC` keeps what the drive holds ahead of later
//! writes, and `F_FULLFSYNC` waits until it is on disk. One call covers every
//! file already handed to that drive. `sync_all` there is `F_FULLFSYNC`. On other
//! systems `sync_all` waits.

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

/// Hands the file's data to the drive. Call `order` or `folders` after it.
#[cfg(not(windows))]
pub(super) fn file(path: &Path) -> io::Result<()> {
    supported(hand_over(&File::open(path)?))
}

/// `FlushFileBuffers` needs write access, which a read-only file refuses.
#[cfg(windows)]
pub(super) fn file(path: &Path) -> io::Result<()> {
    let kept = std::fs::metadata(path)?.permissions();
    super::files::set_permissions(path, 0)?;
    let synced = File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all());
    std::fs::set_permissions(path, kept)?;
    synced
}

/// Keeps the data of each `file` so far ahead of later changes on the disk that
/// holds `path`.
pub(super) fn order(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    drive(&File::open(path)?, libc::F_BARRIERFSYNC)?;
    #[cfg(not(target_os = "macos"))]
    let _ = path;
    Ok(())
}

/// On Unix, waits until the names in these folders are on disk. They share one
/// disk. Undo has to work when a folder refuses to be opened, or when the
/// folder of a file it deletes is gone, so both are skipped. Windows cannot
/// flush a folder, so this does nothing there. NTFS logs renames in order, but
/// only on one disk.
pub(super) fn folders(paths: &[PathBuf]) -> io::Result<()> {
    #[cfg(unix)]
    for path in paths {
        match File::open(path) {
            Ok(folder) => supported(hand_over(&folder))?,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                ) => {}
            Err(error) => return Err(error),
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(folder) = paths.iter().find_map(|path| File::open(path).ok()) {
        drive(&folder, libc::F_FULLFSYNC)?;
    }
    #[cfg(not(unix))]
    let _ = paths;
    Ok(())
}

#[cfg(target_os = "macos")]
fn hand_over(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor stays open while `file` is borrowed.
    match unsafe { libc::fsync(file.as_raw_fd()) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn hand_over(file: &File) -> io::Result<()> {
    file.sync_all()
}

#[cfg(target_os = "macos")]
fn drive(file: &File, command: libc::c_int) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor stays open while `file` is borrowed, and both
    // commands ignore their argument.
    supported(match unsafe { libc::fcntl(file.as_raw_fd(), command) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    })
}

/// A network disk can lack these calls. Discard and Undo still have to work
/// there, without the promise about power cuts.
#[cfg(unix)]
fn supported(synced: io::Result<()>) -> io::Result<()> {
    match synced.as_ref().err().and_then(io::Error::raw_os_error) {
        Some(libc::EBADF | libc::EINVAL | libc::ENOTSUP | libc::ENOTTY) => Ok(()),
        _ => synced,
    }
}
