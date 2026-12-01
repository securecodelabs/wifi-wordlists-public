use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub schema_version: u32,
    pub storage_dir: PathBuf,
    pub wordlists: Vec<Wordlist>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Plain,
    Gzip,
    TarGz,
    Sevenz,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Wordlist {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub source_page: String,
    #[serde(default)]
    pub url: Option<String>,
    pub filename: String,
    pub format: Format,
    #[serde(default)]
    pub download_bytes: Option<u64>,
    #[serde(default)]
    pub unpacked_bytes: Option<u64>,
    pub max_download_bytes: u64,
    pub max_unpacked_bytes: u64,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub md5: Option<String>,
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dictionary: Option<DictionarySource>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DictionarySource {
    pub revision: String,
    pub aff_url: String,
    pub aff_sha256: String,
    pub license_url: String,
    pub license_sha256: String,
}

pub fn safe_component(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && name.len() <= 180,
        "Invalid path component length"
    );
    ensure!(
        !name.ends_with(['.', ' ']) && name != "." && name != "..",
        "Unsafe filename: {name}"
    );
    ensure!(
        !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)),
        "Unsafe filename: {name}"
    );
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "COM¹",
        "COM²", "COM³", "LPT¹", "LPT²", "LPT³",
    ];
    ensure!(
        !reserved.contains(&base.as_str()),
        "Reserved Windows filename: {name}"
    );
    Ok(())
}

pub fn validate_url(value: &str) -> Result<()> {
    let url = reqwest::Url::parse(value).context("Invalid URL")?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && local),
        "Use HTTPS (HTTP permitted only for a loopback test server)"
    );
    ensure!(
        url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "URL must have a host and no embedded credentials or fragment"
    );
    Ok(())
}

impl Wordlist {
    pub fn validate(&self) -> Result<()> {
        safe_component(&self.id)?;
        ensure!(
            self.id != "versions",
            "Catalog ID is reserved for immutable versions"
        );
        if let Some(source) = &self.dictionary {
            ensure!(
                self.format == Format::Plain && self.sha256.is_some(),
                "Dictionary source requires a plain checksummed .dic file"
            );
            for url in [&source.aff_url, &source.license_url] {
                validate_url(url)?;
            }
            for hash in [&source.aff_sha256, &source.license_sha256] {
                ensure!(
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid dictionary source checksum"
                );
            }
            ensure!(
                source.revision.len() == 40
                    && source.revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "Dictionary source must pin a Git revision"
            );
        }
        ensure!(
            self.id.len() <= 64
                && self.id.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'-'
                    || b == b'_'),
            "IDs must contain lowercase ASCII letters, digits, - or _"
        );
        safe_component(&self.filename)?;
        ensure!(
            ![
                "download.partial",
                "resume.json",
                "receipt.json",
                "ready",
                ".wifi-wordlists-entry.json",
                ".sources",
                crate::candidate_counts::CACHE_FILE,
            ]
            .contains(&self.filename.to_ascii_lowercase().as_str()),
            "Filename conflicts with manager metadata"
        );
        ensure!(!self.name.trim().is_empty(), "Name is empty");
        ensure!(!self.license.trim().is_empty(), "License is empty");
        validate_url(&self.source_page)?;
        if let Some(url) = &self.url {
            validate_url(url)?;
        }
        ensure!(
            self.max_download_bytes > 0 && self.max_unpacked_bytes > 0,
            "Size limits must be positive"
        );
        for (digest, len) in [(&self.sha256, 64), (&self.md5, 32)] {
            if let Some(digest) = digest {
                ensure!(
                    digest.len() == len && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid checksum for {}",
                    self.id
                );
            }
        }
        match self.format {
            Format::Gzip => {
                ensure!(
                    self.filename.ends_with(".gz") && !self.filename.ends_with(".tar.gz"),
                    "gzip filename must end in .gz; use tar_gz for tar archives"
                );
                safe_component(self.filename.strip_suffix(".gz").unwrap())
                    .context("Invalid gzip output filename")?;
            }
            Format::TarGz => ensure!(
                self.filename.ends_with(".tar.gz") || self.filename.ends_with(".tgz"),
                "tar_gz filename must end in .tar.gz or .tgz"
            ),
            Format::Sevenz => ensure!(
                self.filename.ends_with(".7z"),
                "sevenz filename must end in .7z"
            ),
            Format::Plain => (),
        }
        Ok(())
    }
    pub fn checksum_label(&self) -> &'static str {
        if self.sha256.is_some() {
            "Publisher SHA-256"
        } else if self.md5.is_some() {
            "Publisher MD5 (integrity only)"
        } else {
            "No publisher checksum; local SHA-256 only"
        }
    }
}

impl Catalog {
    pub fn parse(input: &str) -> Result<Self> {
        let catalog: Self = toml::from_str(input).context("Invalid catalog TOML")?;
        ensure!(catalog.schema_version == 2, "Unsupported catalog schema");
        ensure!(
            !catalog.storage_dir.as_os_str().is_empty(),
            "storage_dir is empty"
        );
        ensure!(
            !catalog.wordlists.is_empty() && catalog.wordlists.len() <= 500,
            "Catalog must contain 1..500 entries"
        );
        let mut ids = HashSet::new();
        for entry in &catalog.wordlists {
            entry
                .validate()
                .with_context(|| format!("Catalog entry {}", entry.id))?;
            if !ids.insert(&entry.id) {
                bail!("Duplicate catalog ID: {}", entry.id);
            }
        }
        Ok(catalog)
    }
    pub fn load(path: &Path) -> Result<(Self, PathBuf)> {
        let path = path
            .canonicalize()
            .context("Cannot find catalog.toml; pass --config PATH")?;
        let input = crate::storage::open_regular(&path)?;
        ensure!(
            input.metadata()?.len() <= 1024 * 1024,
            "Catalog exceeds 1 MiB"
        );
        let mut text = String::new();
        input.take(1024 * 1024 + 1).read_to_string(&mut text)?;
        ensure!(text.len() <= 1024 * 1024, "Catalog exceeds 1 MiB");
        let mut catalog = Self::parse(&text)?;
        if catalog.storage_dir.is_relative() {
            catalog.storage_dir = path.parent().unwrap().join(&catalog.storage_dir);
        }
        Ok((catalog, path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn shipped_catalog() {
        let c = Catalog::parse(include_str!("../catalog.toml")).unwrap();
        assert_eq!(c.wordlists.len(), 14);
        assert!(c.wordlists.iter().all(|e| e.url.is_some()));
        assert!(
            c.wordlists
                .iter()
                .all(|e| e.id != "probable-wpa-collection")
        );
    }

    #[test]
    fn catalog_loading_rejects_non_files_and_oversized_input() {
        let temp = tempfile::tempdir().unwrap();
        let error = Catalog::load(temp.path()).unwrap_err();
        assert!(error.to_string().contains("regular file"), "{error:#}");
        let path = temp.path().join("large.toml");
        fs::write(&path, vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(
            Catalog::load(&path)
                .unwrap_err()
                .to_string()
                .contains("1 MiB")
        );
    }

    #[test]
    fn catalog_entries_require_nonblank_license_provenance() {
        let mut entry = Catalog::parse(include_str!("../catalog.toml"))
            .unwrap()
            .wordlists
            .remove(0);
        for license in ["", " \t\r\n"] {
            entry.license = license.into();
            assert!(
                entry
                    .validate()
                    .unwrap_err()
                    .to_string()
                    .contains("License")
            );
        }
    }
    #[test]
    fn windows_paths_rejected() {
        for path in [
            "../x", "a\\b", "C:x", "nul.txt", "a.", "a ", "a:b", "CON", "",
        ] {
            assert!(safe_component(path).is_err(), "{path}");
        }
    }
    #[test]
    fn urls_checked() {
        for url in [
            "file:///x",
            "http://example.com/a",
            "https://user:pass@example.com/a",
            "https://example.com/#fragment",
        ] {
            assert!(validate_url(url).is_err());
        }
        assert!(validate_url("http://127.0.0.1:8000/file").is_ok());
    }

    #[test]
    fn superscript_windows_device_aliases_are_rejected() {
        for name in [
            "COM¹",
            "com².txt",
            "COM³.tar.gz",
            "LPT¹",
            "lpt².txt",
            "LPT³.gz",
        ] {
            assert!(safe_component(name).is_err(), "{name}");
        }
        for name in ["COM10.txt", "COM¹words.txt", "žodžiai.txt", ".hidden-list"] {
            assert!(safe_component(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn gzip_catalog_names_must_produce_valid_output_names() {
        let mut e = Catalog::parse(include_str!("../catalog.toml"))
            .unwrap()
            .wordlists
            .remove(0);
        e.format = Format::Gzip;
        for name in [".gz", "..gz", "words..gz", "words .gz"] {
            e.filename = name.into();
            assert!(e.validate().is_err(), "{name}");
        }
        for name in ["words.txt.gz", ".hidden.gz", "žodžiai.gz"] {
            e.filename = name.into();
            e.validate().unwrap();
        }
    }
    #[test]
    fn dictionary_sidecar_directory_is_reserved() {
        let mut entry = Catalog::parse(include_str!("../catalog.toml"))
            .unwrap()
            .wordlists
            .remove(0);
        entry.format = Format::Plain;
        for name in [".sources", ".SOURCES"] {
            entry.filename = name.into();
            assert!(entry.validate().is_err(), "{name}");
        }
    }
    #[test]
    fn duplicate_and_unknown_fields_fail() {
        let text = include_str!("../catalog.toml");
        assert!(
            Catalog::parse(
                &text.replace("id = \"rockyou-original\"", "id = \"probable-wpa-top204k\"")
            )
            .is_err()
        );
        assert!(Catalog::parse(&format!("typo = true\n{text}")).is_err());
    }
}
