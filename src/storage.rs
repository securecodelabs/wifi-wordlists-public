use crate::catalog::{Wordlist, safe_component};
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Library {
    pub root: PathBuf,
}

pub struct LibraryLock {
    _file: File,
}

impl Drop for LibraryLock {
    fn drop(&mut self) {
        // Release ownership explicitly: a concurrently forked child can retain
        // the open file description until exec, even after our File is closed.
        let _ = FileExt::unlock(&self._file);
    }
}

#[derive(Default, Clone, Debug)]
pub struct LocalState {
    pub archive: u64,
    pub partial: u64,
    pub ready: bool,
    pub receipt: Option<Receipt>,
}
impl LocalState {
    pub fn label(&self) -> &'static str {
        if self.ready {
            "Ready"
        } else if self.archive > 0 {
            "Downloaded"
        } else if self.partial > 0 {
            "Paused"
        } else {
            "Not downloaded"
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub bytes: u64,
    pub sha256: String,
    pub md5: String,
    pub verification: String,
    pub source: String,
}

pub fn reject_link(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink(),
                "Refusing symbolic link: {}",
                path.display()
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0,
                    "Refusing reparse point: {}",
                    path.display()
                );
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Reject special files before opening: opening a FIFO can block before callers
/// get a chance to inspect the handle or respond to cancellation.
pub fn open_regular(path: &Path) -> Result<File> {
    reject_link(path)?;
    ensure!(
        fs::metadata(path)?.is_file(),
        "Expected a regular file: {}",
        path.display()
    );
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "Expected a regular file: {}",
        path.display()
    );
    Ok(file)
}

impl Library {
    pub fn open(root: &Path) -> Result<(Self, LibraryLock)> {
        reject_link(root)?;
        fs::create_dir_all(root).context("Cannot create library directory")?;
        let library = Self {
            root: root.canonicalize()?,
        };
        let lock_path = library.root.join(".wifi-wordlists.lock");
        reject_link(&lock_path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        file.try_lock_exclusive()
            .context("This library is already open in another wifi-wordlists process")?;
        crate::cleanup::interrupted(&library.root)?;
        Ok((library, LibraryLock { _file: file }))
    }
    pub fn dir(&self, entry: &Wordlist) -> Result<PathBuf> {
        entry.validate()?;
        reject_link(&self.root)?;
        let dir = self.root.join(&entry.id);
        reject_link(&dir)?;
        if dir.try_exists()? {
            ensure!(
                dir.is_dir(),
                "Entry path is not a directory: {}",
                dir.display()
            );
        }
        Ok(dir)
    }
    pub fn prepare(&self, entry: &Wordlist) -> Result<()> {
        let dir = self.dir(entry)?;
        if !dir.exists() {
            fs::create_dir(&dir)?;
        }
        let marker = dir.join(".wifi-wordlists-entry.json");
        reject_link(&marker)?;
        if !marker.exists() {
            ensure!(
                fs::read_dir(&dir)?.next().is_none(),
                "Directory is not owned by this manager: {}. Choose a different catalog ID or storage folder",
                dir.display()
            );
            write_json(
                &marker,
                &serde_json::json!({"schema_version": 2, "id": entry.id}),
            )?;
        }
        self.require_owned(entry)
    }
    pub(crate) fn require_owned(&self, entry: &Wordlist) -> Result<()> {
        let marker = self.dir(entry)?.join(".wifi-wordlists-entry.json");
        reject_link(&marker)?;
        ensure!(
            fs::metadata(&marker)
                .map(|m| m.len() < 4096 && m.is_file())
                .unwrap_or(false),
            "Missing or invalid entry ownership marker"
        );
        let value: serde_json::Value = serde_json::from_slice(&fs::read(marker)?)?;
        ensure!(
            value["schema_version"] == 2 && value["id"] == entry.id,
            "Entry ownership marker does not match catalog ID"
        );
        Ok(())
    }
    pub fn paths(&self, entry: &Wordlist) -> Result<Paths> {
        let dir = self.dir(entry)?;
        let paths = Paths {
            archive: dir.join(&entry.filename),
            partial: dir.join("download.partial"),
            resume: dir.join("resume.json"),
            receipt: dir.join("receipt.json"),
            ready: dir.join("ready"),
            dir,
        };
        for path in [
            &paths.archive,
            &paths.partial,
            &paths.resume,
            &paths.receipt,
            &paths.ready,
        ] {
            reject_link(path)?;
        }
        Ok(paths)
    }
    pub fn state(&self, entry: &Wordlist) -> Result<LocalState> {
        let p = self.paths(entry)?;
        let size = |path: &Path, allow_empty: bool| -> Result<u64> {
            match fs::metadata(path) {
                Ok(meta) => {
                    ensure!(
                        meta.is_file(),
                        "Expected a regular file: {}",
                        path.display()
                    );
                    ensure!(
                        allow_empty || meta.len() > 0,
                        "Empty archive: {}",
                        path.display()
                    );
                    Ok(meta.len())
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
                Err(error) => {
                    Err(error).with_context(|| format!("Cannot inspect {}", path.display()))
                }
            }
        };
        let ready = match fs::metadata(&p.ready) {
            Ok(meta) => {
                ensure!(
                    meta.is_dir(),
                    "Expected an extracted directory: {}",
                    p.ready.display()
                );
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error).context("Cannot inspect extracted directory"),
        };
        let receipt = match fs::metadata(&p.receipt) {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && meta.len() < 65536,
                    "Invalid saved receipt: expected a file smaller than 64 KiB"
                );
                let receipt: Receipt = serde_json::from_slice(&fs::read(&p.receipt)?)
                    .context("Invalid saved receipt; refusing to discard its integrity record")?;
                ensure!(
                    receipt.bytes > 0
                        && !receipt.source.trim().is_empty()
                        && !receipt.verification.trim().is_empty(),
                    "Invalid saved receipt fields"
                );
                for (hash, len) in [(&receipt.sha256, 64), (&receipt.md5, 32)] {
                    ensure!(
                        hash.len() == len && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                        "Invalid saved receipt digest"
                    );
                }
                Some(receipt)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).context("Cannot read saved receipt"),
        };
        Ok(LocalState {
            archive: size(&p.archive, false)?,
            partial: size(&p.partial, true)?,
            ready,
            receipt,
        })
    }
    pub fn check_space(&self, bytes: u64) -> Result<()> {
        let available = fs2::available_space(&self.root)?;
        ensure!(
            bytes.saturating_add(16 * 1024 * 1024) < available,
            "Insufficient free space: need about {bytes} bytes plus 16 MiB reserve; available {available}"
        );
        Ok(())
    }
    pub fn ready_files(&self, entry: &Wordlist) -> Result<Vec<PathBuf>> {
        let root = self.paths(entry)?.ready;
        if !root.try_exists()? {
            return Ok(Vec::new());
        }
        ensure!(
            root.is_dir(),
            "Expected an extracted directory: {}",
            root.display()
        );
        self.check_tree(&root)?;
        let mut pending = vec![root];
        let mut files = Vec::new();
        while let Some(path) = pending.pop() {
            if path.is_dir() {
                for item in fs::read_dir(path)? {
                    pending.push(item?.path());
                }
            } else if path.is_file() {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }
    pub fn delete(&self, entry: &Wordlist, kind: DeleteKind) -> Result<()> {
        let p = self.paths(entry)?;
        if !p.dir.try_exists()? {
            return Ok(());
        }
        self.require_owned(entry)?;
        match kind {
            DeleteKind::Archive => {
                self.remove(&p.archive)?;
                self.remove(&p.partial)?;
                self.remove(&p.resume)?;
                self.remove(&p.receipt)?;
            }
            DeleteKind::Ready => {
                self.remove(&p.ready)?;
                self.remove(&p.dir.join(crate::candidate_counts::CACHE_FILE))?;
            }
            DeleteKind::All => self.remove(&p.dir)?,
        }
        Ok(())
    }
    pub fn remove(&self, target: &Path) -> Result<()> {
        ensure!(
            target.is_absolute() && target.starts_with(&self.root) && target != self.root,
            "Deletion outside library refused"
        );
        if !target.try_exists()? {
            reject_link(target)?;
            return Ok(());
        }
        self.check_tree(target)?;
        let canonical = target.canonicalize()?;
        ensure!(
            canonical.starts_with(&self.root) && canonical != self.root,
            "Deletion target escaped library"
        );
        if canonical.is_dir() {
            fs::remove_dir_all(&canonical)?;
        } else {
            fs::remove_file(&canonical)?;
        }
        Ok(())
    }
    pub fn check_tree(&self, target: &Path) -> Result<()> {
        ensure!(target.starts_with(&self.root), "Path outside library");
        let mut cursor = target;
        while cursor != self.root {
            reject_link(cursor)?;
            cursor = cursor.parent().context("Invalid library path")?;
        }
        let mut todo = vec![target.to_path_buf()];
        let mut count = 0;
        while let Some(path) = todo.pop() {
            count += 1;
            ensure!(count <= 100000, "Too many local entries to inspect");
            reject_link(&path)?;
            if path.is_dir() {
                for child in fs::read_dir(path)? {
                    todo.push(child?.path());
                }
            }
        }
        Ok(())
    }
}

pub struct Paths {
    pub dir: PathBuf,
    pub archive: PathBuf,
    pub partial: PathBuf,
    pub resume: PathBuf,
    pub receipt: PathBuf,
    pub ready: PathBuf,
}
#[derive(Clone, Copy, Debug)]
pub enum DeleteKind {
    Archive,
    Ready,
    All,
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    reject_link(path)?;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("No parent")?)?;
    serde_json::to_writer_pretty(&mut temp, value)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    crate::durability::rename(temp.path(), path)?;
    Ok(())
}

// Treat slash AND backslash as separators even on Unix; Windows ADS/reserved names
// and case-insensitive collisions must not escape or alias the staging directory.
pub fn archive_path(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.starts_with(['/', '\\']) && name.len() <= 2000,
        "Absolute or excessively long archive path"
    );
    let mut result = PathBuf::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        safe_component(part)?;
        result.push(part);
    }
    ensure!(!result.as_os_str().is_empty(), "Empty archive path");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_paths() {
        for name in [
            "../x",
            "/x",
            "C:/x",
            "a/../../x",
            "a\\..\\x",
            "a/nul.txt",
            "a:x",
            "//host/x",
        ] {
            assert!(archive_path(name).is_err(), "{name}");
        }
        assert_eq!(archive_path("./a/b.txt").unwrap(), PathBuf::from("a/b.txt"));
    }
    #[test]
    fn exclusive_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, guard) = Library::open(tmp.path()).unwrap();
        assert!(Library::open(tmp.path()).is_err());
        drop(guard);
        assert!(Library::open(tmp.path()).is_ok());
    }
    #[test]
    fn cannot_delete_root_or_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        assert!(lib.remove(&lib.root).is_err());
        assert!(lib.remove(tmp.path()).is_err());
    }
}
