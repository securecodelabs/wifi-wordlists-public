//! Immutable local versions. Callers hold the Library lock for every operation.
use crate::{
    engine::Control,
    storage::{Library, open_regular, reject_link, write_json},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub const STRIDE: u64 = 4096;
pub const MAX_LINE: u64 = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub sha256: String,
    pub bytes: u64,
    pub lines: u64,
    pub histogram: Vec<u64>,
    pub oversized: u64,
    pub format: String,
    pub index_stride: u64,
    pub index_sha256: String,
    pub provenance: serde_json::Value,
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn versions_dir(library: &Library) -> Result<PathBuf> {
    let path = library.root.join("versions");
    reject_link(&path)?;
    Ok(path)
}

pub fn directory(library: &Library, id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() == 64
            && id
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "Invalid immutable wordlist ID"
    );
    let path = versions_dir(library)?.join(id);
    reject_link(&path)?;
    Ok(path)
}

pub fn read_line(reader: &mut impl BufRead, buffer: &mut Vec<u8>) -> Result<usize> {
    buffer.clear();
    let size = reader.take(MAX_LINE + 1).read_until(b'\n', buffer)?;
    ensure!(size as u64 <= MAX_LINE, "Wordlist line exceeds 1 MiB");
    Ok(size)
}

fn word_bytes(line: &[u8], format: &str, first: bool) -> Result<usize> {
    ensure!(
        !first || !line.starts_with(b"\xff\xfe") && !line.starts_with(b"\xfe\xff"),
        "UTF-16 wordlists are unsupported"
    );
    let line = if first && format == "text" {
        line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
    } else {
        line
    };
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if format == "hex" {
        ensure!(
            line.len().is_multiple_of(2) && line.iter().all(u8::is_ascii_hexdigit),
            "Malformed hexadecimal wordlist line"
        );
        Ok(line.len() / 2)
    } else {
        Ok(line.len())
    }
}

pub fn register(
    library: &Library,
    source: &Path,
    format: &str,
    provenance: serde_json::Value,
    max_bytes: u64,
    control: &Control,
) -> Result<Manifest> {
    ensure!(max_bytes > 0, "Wordlist size limit must be positive");
    ensure!(
        serde_json::to_vec(&provenance)?.len() <= 512 * 1024,
        "Wordlist provenance exceeds 512 KiB"
    );
    ensure!(
        matches!(format, "text" | "hex"),
        "Wordlist format must be text or hex"
    );
    control.check()?;
    let input = open_regular(source)?;
    let initial = input.metadata()?;
    ensure!(
        initial.is_file() && initial.len() <= max_bytes,
        "Input is not a regular file or exceeds the size limit"
    );
    library.check_space(initial.len())?;
    let root = versions_dir(library)?;
    fs::create_dir_all(&root)?;
    crate::durability::directory(&library.root)?;
    let staging = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(&root)?;
    let mut reader = BufReader::new(input);
    let mut output = BufWriter::new(File::create(staging.path().join("words.txt"))?);
    let mut index = BufWriter::new(File::create(staging.path().join("index.bin"))?);
    let mut content_hash = Sha256::new();
    let mut index_hash = Sha256::new();
    let mut manifest = Manifest {
        schema_version: 2,
        id: String::new(),
        sha256: String::new(),
        bytes: 0,
        lines: 0,
        histogram: vec![0; 64],
        oversized: 0,
        format: format.into(),
        index_stride: STRIDE,
        index_sha256: String::new(),
        provenance,
    };
    let mut line = Vec::new();
    control.phase("Register wordlist", 0, Some(initial.len()));
    while read_line(&mut reader, &mut line)? > 0 {
        control.check()?;
        ensure!(
            manifest
                .bytes
                .checked_add(line.len() as u64)
                .is_some_and(|n| n <= max_bytes),
            "Wordlist exceeds the size limit"
        );
        if manifest.lines.is_multiple_of(STRIDE) {
            let bytes = manifest.bytes.to_le_bytes();
            index.write_all(&bytes)?;
            index_hash.update(bytes);
            library.check_space(0)?;
        }
        let length = word_bytes(&line, format, manifest.lines == 0)?;
        if length < 64 {
            manifest.histogram[length] += 1;
        } else {
            manifest.oversized += 1;
        }
        content_hash.update(&line);
        output.write_all(&line)?;
        manifest.bytes += line.len() as u64;
        manifest.lines += 1;
        control.update(manifest.bytes);
    }
    let final_meta = reader.get_ref().metadata()?;
    ensure!(
        initial.len() == manifest.bytes && initial.modified()? == final_meta.modified()?,
        "Input changed during import"
    );
    control.check()?;
    output.flush()?;
    output.get_ref().sync_all()?;
    index.flush()?;
    index.get_ref().sync_all()?;
    drop(output);
    drop(index);
    manifest.sha256 = format!("{:x}", content_hash.finalize());
    manifest.index_sha256 = format!("{:x}", index_hash.finalize());
    manifest.id = digest(&serde_json::to_vec(&manifest)?);
    write_json(&staging.path().join("manifest.json"), &manifest)?;
    let destination = directory(library, &manifest.id)?;
    if destination.exists() {
        let existing = verify(library, &manifest.id, control)?;
        ensure!(
            serde_json::to_value(&existing)? == serde_json::to_value(&manifest)?,
            "Existing version identity conflict"
        );
    } else {
        crate::durability::directory(staging.path())?;
        crate::durability::rename(staging.path(), &destination)?;
    }
    Ok(manifest)
}

pub fn info(library: &Library, id: &str) -> Result<Manifest> {
    let dir = directory(library, id)?;
    let path = dir.join("manifest.json");
    let input = open_regular(&path)?;
    ensure!(
        input.metadata()?.len() <= 1024 * 1024,
        "Manifest exceeds 1 MiB"
    );
    let mut bytes = Vec::new();
    input.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1024 * 1024, "Manifest exceeds 1 MiB");
    let mut manifest: Manifest = serde_json::from_slice(&bytes)?;
    ensure!(
        manifest.schema_version == 2
            && manifest.id == id
            && manifest.index_stride == STRIDE
            && manifest.histogram.len() == 64
            && matches!(manifest.format.as_str(), "text" | "hex"),
        "Unsupported or invalid wordlist manifest"
    );
    manifest.id.clear();
    ensure!(
        digest(&serde_json::to_vec(&manifest)?) == id,
        "Wordlist manifest identity mismatch"
    );
    manifest.id = id.into();
    for (name, size) in [
        ("words.txt", manifest.bytes),
        ("index.bin", manifest.lines.div_ceil(STRIDE) * 8),
    ] {
        let file = dir.join(name);
        reject_link(&file)?;
        let metadata = fs::metadata(file)?;
        ensure!(
            metadata.is_file() && metadata.len() == size,
            "Wordlist or index size changed; run library verify"
        );
    }
    Ok(manifest)
}

pub fn file_hash(path: &Path, control: &Control) -> Result<String> {
    control.check()?;
    let mut file = open_regular(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        control.check()?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub fn verify(library: &Library, id: &str, control: &Control) -> Result<Manifest> {
    let manifest = info(library, id)?;
    let dir = directory(library, id)?;
    ensure!(
        file_hash(&dir.join("words.txt"), control)? == manifest.sha256,
        "Wordlist checksum mismatch"
    );
    ensure!(
        file_hash(&dir.join("index.bin"), control)? == manifest.index_sha256,
        "Wordlist index checksum mismatch"
    );
    Ok(manifest)
}

pub fn list(library: &Library) -> Result<Vec<Manifest>> {
    let root = versions_dir(library)?;
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for item in fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            entries.push(info(library, &name)?);
        }
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(entries)
}

pub fn references(library: &Library, id: &str) -> Result<Vec<String>> {
    info(library, id)?;
    let dir = directory(library, id)?.join("references");
    reject_link(&dir)?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut names = fs::read_dir(dir)?
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

pub fn reference(library: &Library, id: &str, name: &str, retain: bool) -> Result<()> {
    crate::catalog::safe_component(name)?;
    ensure!(
        name.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_')),
        "Reference names must contain only lowercase ASCII letters, digits, - or _"
    );
    info(library, id)?;
    let dir = directory(library, id)?.join("references");
    reject_link(&dir)?;
    let path = dir.join(name);
    reject_link(&path)?;
    if path.try_exists()? {
        ensure!(
            fs::metadata(&path)?.is_file() && fs::metadata(&path)?.len() <= 4096,
            "Invalid reference record"
        );
        let record: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(
            record["schema_version"] == 2 && record["reference"] == name,
            "Reference record identity mismatch"
        );
    }
    if retain {
        fs::create_dir_all(&dir)?;
        crate::durability::directory(dir.parent().context("Reference directory has no parent")?)?;
        write_json(
            &path,
            &serde_json::json!({"schema_version":2,"reference":name}),
        )?;
    } else if path.exists() {
        crate::durability::remove(
            &path,
            dir.parent().context("Reference directory has no parent")?,
        )?;
    }
    Ok(())
}

pub fn delete(library: &Library, id: &str) -> Result<()> {
    ensure!(
        references(library, id)?.is_empty(),
        "Wordlist is referenced; release references before deleting"
    );
    let dir = directory(library, id)?;
    // Validate every descendant before recursive removal; no links or external paths.
    let mut pending = vec![dir.clone()];
    while let Some(path) = pending.pop() {
        reject_link(&path)?;
        if path.is_dir() {
            for entry in fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
        }
    }
    ensure!(
        dir.starts_with(versions_dir(library)?),
        "Invalid managed deletion path"
    );
    crate::durability::remove(&dir, &versions_dir(library)?)?;
    Ok(())
}

/// Physical line offsets, not GPU candidate offsets. Integrity is checked separately.
pub fn sample(
    library: &Library,
    id: &str,
    offset: u64,
    count: u32,
    control: &Control,
) -> Result<Vec<serde_json::Value>> {
    control.check()?;
    ensure!(count <= 1000, "Sample count must be at most 1000");
    let manifest = info(library, id)?;
    if offset >= manifest.lines || count == 0 {
        return Ok(Vec::new());
    }
    let dir = directory(library, id)?;
    ensure!(
        file_hash(&dir.join("index.bin"), control)? == manifest.index_sha256,
        "Wordlist index checksum mismatch"
    );
    let mut index = open_regular(&dir.join("index.bin"))?;
    index.seek(SeekFrom::Start((offset / STRIDE) * 8))?;
    let mut bytes = [0; 8];
    index.read_exact(&mut bytes)?;
    let position = u64::from_le_bytes(bytes);
    ensure!(position < manifest.bytes, "Invalid index offset");
    let mut input = BufReader::new(open_regular(&dir.join("words.txt"))?);
    input.seek(SeekFrom::Start(position))?;
    let mut buffer = Vec::new();
    for _ in 0..offset % STRIDE {
        control.check()?;
        ensure!(
            read_line(&mut input, &mut buffer)? > 0,
            "Truncated wordlist"
        );
    }
    let mut result = Vec::new();
    for _ in 0..count {
        control.check()?;
        if read_line(&mut input, &mut buffer)? == 0 {
            break;
        }
        let line = buffer.strip_suffix(b"\n").unwrap_or(&buffer);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        ensure!(
            line.len() <= 4096,
            "Sample line exceeds 4096 bytes; file remains available for streaming"
        );
        result.push(serde_json::json!({"text":std::str::from_utf8(line).ok(), "hex":line.iter().map(|b|format!("{b:02x}")).collect::<String>()}));
    }
    Ok(result)
}
