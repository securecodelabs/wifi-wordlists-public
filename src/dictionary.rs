//! Paired, pinned Hunspell inputs downloaded with the existing resumable downloader.
use crate::{
    catalog::{Format, Wordlist},
    engine::Control,
    storage::Library,
    versions::file_hash,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::PathBuf};

fn extras(entry: &Wordlist) -> Result<Vec<Wordlist>> {
    let source = entry
        .dictionary
        .as_ref()
        .context("Catalog entry is not a Hunspell dictionary")?;
    Ok([
        ("aff", "dictionary.aff", &source.aff_url, &source.aff_sha256),
        (
            "license",
            "COPYING",
            &source.license_url,
            &source.license_sha256,
        ),
    ]
    .into_iter()
    .map(|(id, filename, url, hash)| {
        let mut extra = entry.clone();
        extra.id = id.into();
        extra.filename = filename.into();
        extra.url = Some(url.clone());
        extra.sha256 = Some(hash.clone());
        extra.md5 = None;
        extra.format = Format::Plain;
        extra.dictionary = None;
        extra.download_bytes = None;
        extra.unpacked_bytes = None;
        extra.max_download_bytes = 2 * 1024 * 1024;
        extra.max_unpacked_bytes = extra.max_download_bytes;
        extra
    })
    .collect())
}

pub fn download_sources(library: &Library, entry: &Wordlist, control: &Control) -> Result<()> {
    if entry.dictionary.is_none() {
        return Ok(());
    }
    let (sources, _lock) = Library::open(&library.dir(entry)?.join(".sources"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    for extra in extras(entry)? {
        sources.prepare(&extra)?;
        let path = sources.paths(&extra)?.archive;
        if path.exists()
            && file_hash(&path, control)?.eq_ignore_ascii_case(extra.sha256.as_deref().unwrap())
        {
            continue;
        }
        runtime.block_on(crate::download::download(&sources, &extra, control))?;
    }
    Ok(())
}

pub fn inputs(
    library: &Library,
    entry: &Wordlist,
    control: &Control,
) -> Result<(PathBuf, PathBuf, serde_json::Value)> {
    let primary = library.paths(entry)?.archive;
    ensure!(
        file_hash(&primary, control)?.eq_ignore_ascii_case(
            entry
                .sha256
                .as_deref()
                .context("Missing dictionary checksum")?,
        ),
        "Dictionary source checksum mismatch"
    );
    let source = entry
        .dictionary
        .as_ref()
        .context("Entry is not a dictionary")?;
    let sources = Library {
        root: library.dir(entry)?.join(".sources"),
    };
    crate::storage::reject_link(&sources.root)?;
    let extras = extras(entry)?;
    let mut paths = Vec::new();
    for extra in &extras {
        let path = sources.paths(extra)?.archive;
        ensure!(
            file_hash(&path, control)?.eq_ignore_ascii_case(extra.sha256.as_deref().unwrap()),
            "Paired dictionary file checksum mismatch"
        );
        paths.push(path);
    }
    let license = fs::read_to_string(&paths[1])?;
    Ok((
        primary,
        paths.remove(0),
        serde_json::json!({"catalog_id":entry.id,"url":entry.url,"revision":source.revision,"dictionary_sha256":entry.sha256,"affix_sha256":source.aff_sha256,"license_sha256":source.license_sha256,"license":entry.license,"license_text":license}),
    ))
}
