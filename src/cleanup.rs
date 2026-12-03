//! Remove only manager-owned, unpublished staging while holding the library lock.
use crate::storage::reject_link;
use anyhow::{Result, ensure};
use std::{fs, path::Path};

fn staged(directory: &Path, prefixes: &[&str], root: &Path) -> Result<()> {
    reject_link(directory)?;
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !prefixes
            .iter()
            .any(|prefix| entry.file_name().to_string_lossy().starts_with(prefix))
        {
            continue;
        }
        let path = entry.path();
        reject_link(&path)?;
        ensure!(
            path.canonicalize()?.starts_with(root),
            "Staging escaped library"
        );
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

pub fn interrupted(root: &Path) -> Result<()> {
    staged(root, &[".prepare-"], root)?;
    let versions = root.join("versions");
    staged(&versions, &[".import-", ".removed-"], root)?;
    if versions.exists() {
        for entry in fs::read_dir(&versions)? {
            let entry = entry?;
            let id = entry.file_name();
            let id = id.to_string_lossy();
            if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                staged(&entry.path(), &[".removed-"], root)?;
            }
        }
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let marker = entry.path().join(".wifi-wordlists-entry.json");
        if entry.file_type()?.is_dir() && marker.is_file() {
            reject_link(&marker)?;
            staged(&entry.path(), &[".unpacking-"], root)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn removes_interrupted_staging_and_keeps_completed_data() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for path in [
            ".prepare-old",
            "versions/.import-old",
            "versions/.removed-old",
            "catalog/.unpacking-old",
        ] {
            std::fs::create_dir_all(root.join(path)).unwrap();
            std::fs::write(root.join(path).join("scratch"), b"partial").unwrap();
        }
        std::fs::write(root.join("catalog/.wifi-wordlists-entry.json"), b"{}").unwrap();
        std::fs::write(root.join("catalog/download.partial"), b"resumable").unwrap();
        let (library, _lock) = crate::storage::Library::open(root).unwrap();
        assert!(!library.root.join(".prepare-old").exists());
        assert_eq!(std::fs::read_dir(root.join("versions")).unwrap().count(), 0);
        assert!(!root.join("catalog/.unpacking-old").exists());
        assert_eq!(
            std::fs::read(root.join("catalog/download.partial")).unwrap(),
            b"resumable"
        );
    }
}
