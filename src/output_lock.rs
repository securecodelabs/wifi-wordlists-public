//! Cross-process destination locks, independent of the source library/capture.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

const DIRECTORY: &str = ".wifi-output-locks";

pub struct OutputLocks(Vec<File>);

impl OutputLocks {
    pub fn acquire<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Result<Self> {
        let mut ordered = BTreeMap::new();
        for path in paths {
            ordered.insert(lock_path(path)?, path);
        }
        let mut locks = Self(Vec::new());
        for (path, destination) in ordered {
            reject_redirect(&path)?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .with_context(|| {
                    format!("Cannot open output lock for {}", destination.display())
                })?;
            let metadata = file.metadata()?;
            ensure!(
                metadata.is_file() && metadata.len() == 0,
                "Invalid output lock"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(metadata.nlink() == 1, "Output lock must not be a hard link");
            }
            fs2::FileExt::try_lock_exclusive(&file)
                .with_context(|| format!("Output is busy: {}", destination.display()))?;
            locks.0.push(file);
        }
        Ok(locks)
    }
}

impl Drop for OutputLocks {
    fn drop(&mut self) {
        for file in &self.0 {
            // Explicit unlock also covers a child forked before its exec closes FDs.
            let _ = fs2::FileExt::unlock(file);
        }
        // Keep the lock inodes. Unlinking allows another writer to lock a new
        // inode while a contender still holds the old one. OS locks die on exit.
    }
}

fn lock_path(destination: &Path) -> Result<PathBuf> {
    let name = destination.file_name().context("Missing output filename")?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.join(name).components().any(|part| {
            part.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(DIRECTORY)
        }),
        "The .wifi-output-locks directory is reserved for output ownership"
    );
    let directory = parent.join(DIRECTORY);
    match fs::create_dir(&directory) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    reject_redirect(&directory)?;
    ensure!(
        directory.is_dir(),
        "Output lock directory is not a directory"
    );
    // Keep the original filename: filesystem case rules also apply to its lock,
    // and no suffix is added to names near the filesystem's length limit.
    Ok(directory.join(name))
}

fn reject_redirect(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                !metadata.file_type().is_symlink(),
                "Output lock path is a symbolic link"
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    "Output lock path is a reparse point"
                );
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
