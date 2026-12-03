//! Publication barriers for the managed library. The caller holds its coarse lock.
use anyhow::{Context, Result};
use std::{fs, path::Path};

pub fn directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path; // Windows uses write-through rename below; directories cannot be flushed this way.
    Ok(())
}

pub fn rename(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // SAFETY: both UTF-16 buffers are NUL-terminated and live throughout the call.
        let moved = unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(not(windows))]
    fs::rename(source, destination)?;
    directory(destination.parent().context("Publication has no parent")?)?;
    if source.parent() != destination.parent() {
        directory(source.parent().context("Source has no parent")?)?;
    }
    Ok(())
}

/// Move out of the visible namespace durably before recursive/file cleanup.
/// A crash can leave a hidden tombstone, never a resurrected version/reference.
pub fn remove(path: &Path, trash_parent: &Path) -> Result<()> {
    let trash = tempfile::Builder::new()
        .prefix(".removed-")
        .tempfile_in(trash_parent)?;
    let destination = trash.path().to_owned();
    trash.close()?;
    rename(path, &destination)?;
    if destination.is_dir() {
        fs::remove_dir_all(&destination)?;
    } else {
        fs::remove_file(&destination)?;
    }
    directory(trash_parent)
}
