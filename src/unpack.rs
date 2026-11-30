use crate::{
    candidate_counts::{self, Counter, Records},
    catalog::{Format, Wordlist},
    engine::{Control, copy_stream, verify},
    storage::{Library, archive_path},
};
use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read},
    path::Path,
    rc::Rc,
};

const TAR_METADATA_PER_ENTRY: u64 = 1024 * 1024;
const TAR_METADATA_TOTAL: u64 = 32 * 1024 * 1024;

// tar processes GNU/PAX metadata internally before yielding an entry. Bound
// those reads separately from streamed file payloads so large extensions cannot
// bypass our output limit by allocating an unbounded metadata buffer.
struct TarReadGuard<'a, R> {
    inner: R,
    control: &'a Control,
    metadata_remaining: Rc<Cell<Option<u64>>>,
    metadata_total: u64,
}

impl<R: Read> Read for TarReadGuard<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.control.check().map_err(io::Error::other)?;
        let budget = self.metadata_remaining.get();
        let length = budget.map_or(buffer.len(), |remaining| {
            buffer.len().min((remaining + 1) as usize)
        });
        let n = self.inner.read(&mut buffer[..length])?;
        if let Some(remaining) = budget {
            self.metadata_total += n as u64;
            if n as u64 > remaining || self.metadata_total > TAR_METADATA_TOTAL {
                return Err(io::Error::other(
                    "Tar metadata limit exceeded (1 MiB per entry, 32 MiB total)",
                ));
            }
            self.metadata_remaining.set(Some(remaining - n as u64));
        }
        Ok(n)
    }
}

#[derive(Default)]
struct ArchivePaths {
    entries: HashSet<String>,
    nodes: HashMap<String, (String, bool)>,
}

impl ArchivePaths {
    fn register(&mut self, relative: &Path, directory: bool) -> Result<()> {
        let spelling = relative
            .to_str()
            .context("Archive path is not UTF-8")?
            .replace('\\', "/");
        ensure!(self.entries.len() < 10000, "Archive exceeds 10,000 entries");
        ensure!(
            self.entries.insert(spelling.to_lowercase()),
            "Duplicate or case-colliding archive path: {spelling}"
        );
        // Track implicit parents too: Lists/a.txt and lists/b.txt must not
        // silently merge two differently named directories on Windows.
        let mut components = spelling.split('/').peekable();
        let mut prefix = String::new();
        while let Some(component) = components.next() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            let is_directory = directory || components.peek().is_some();
            let key = prefix.to_lowercase();
            if let Some((original, was_directory)) = self.nodes.get(&key) {
                ensure!(
                    original == &prefix && *was_directory == is_directory,
                    "Conflicting archive path spelling or type: {prefix}"
                );
            } else {
                ensure!(
                    self.nodes.len() < 10000,
                    "Archive exceeds 10,000 output paths including parent directories"
                );
                self.nodes.insert(key, (prefix.clone(), is_directory));
            }
        }
        Ok(())
    }
}

struct Extraction<'a> {
    base: &'a Path,
    limit: u64,
    done: u64,
    paths: ArchivePaths,
    control: &'a Control,
    files: usize,
    counts: Records,
}

struct CountedRead<'a> {
    input: &'a mut dyn Read,
    counter: Counter,
}
impl Read for CountedRead<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = self.input.read(buffer)?;
        self.counter.update(&buffer[..n]);
        Ok(n)
    }
}
impl Extraction<'_> {
    fn entry(
        &mut self,
        name: &str,
        directory: bool,
        size: Option<u64>,
        input: &mut dyn Read,
    ) -> Result<()> {
        self.control.check()?;
        let relative = archive_path(name)?;
        self.paths.register(&relative, directory)?;
        let target = self.base.join(&relative);
        if directory {
            fs::create_dir_all(target)?;
            return Ok(());
        }
        ensure!(
            size.is_none_or(|n| n <= self.limit.saturating_sub(self.done)),
            "Unpacked size exceeds configured limit"
        );
        fs::create_dir_all(target.parent().context("No archive parent")?)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&target)?;
        let before = self.done;
        self.control
            .progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .current_file = Some(name.chars().take(512).collect());
        let mut counted = CountedRead {
            input,
            counter: Counter::default(),
        };
        self.done = copy_stream(&mut counted, &mut file, self.limit, self.control, self.done)?;
        ensure!(
            size.is_none_or(|n| n == self.done - before),
            "Truncated archive entry"
        );
        file.sync_all()?;
        // Windows may finalize the write timestamp only when the writer closes.
        drop(file);
        self.counts.insert(
            relative.to_string_lossy().replace('\\', "/"),
            candidate_counts::record(counted.counter.finish(), &fs::metadata(&target)?)?,
        );
        self.files += 1;
        self.control
            .progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .files_done = self.files;
        Ok(())
    }
}

pub fn unpack(library: &Library, entry: &Wordlist, control: &Control) -> Result<()> {
    let paths = library.paths(entry)?;
    ensure!(
        !paths.ready.exists(),
        "Ready files already exist; delete them explicitly before unpacking again"
    );
    let receipt = verify(library, entry, control)?;
    // A plain file is copied byte-for-byte, so its verified length is exact.
    // Catalog estimates and ceilings may be much larger than the actual file.
    let expected = if entry.format == Format::Plain {
        Some(receipt.bytes)
    } else {
        entry.unpacked_bytes
    };
    if entry.format != Format::Sevenz {
        library.check_space(expected.unwrap_or(entry.max_unpacked_bytes))?;
    }
    let temp = tempfile::Builder::new()
        .prefix(".unpacking-")
        .tempdir_in(&paths.dir)?;
    control.phase("Unpacking", 0, expected);
    control
        .progress
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .total_estimated = entry.format != Format::Plain && expected.is_some();
    let mut out = Extraction {
        base: temp.path(),
        limit: entry.max_unpacked_bytes,
        done: 0,
        paths: ArchivePaths::default(),
        control,
        files: 0,
        counts: Records::new(),
    };
    match entry.format {
        Format::Plain => {
            let mut input = BufReader::new(File::open(&paths.archive)?);
            out.entry(
                &entry.filename,
                false,
                Some(input.get_ref().metadata()?.len()),
                &mut input,
            )?;
        }
        Format::Gzip => {
            let mut input = MultiGzDecoder::new(BufReader::new(File::open(&paths.archive)?));
            out.entry(
                entry
                    .filename
                    .strip_suffix(".gz")
                    .context("Missing .gz extension")?,
                false,
                None,
                &mut input,
            )?;
        }
        Format::TarGz => {
            let gzip = MultiGzDecoder::new(BufReader::new(File::open(&paths.archive)?));
            let metadata_remaining = Rc::new(Cell::new(None));
            let reader = TarReadGuard {
                inner: gzip,
                control,
                metadata_remaining: Rc::clone(&metadata_remaining),
                metadata_total: 0,
            };
            let mut archive = tar::Archive::new(reader);
            let mut entries = archive.entries()?;
            let mut count = 0;
            loop {
                metadata_remaining.set(Some(TAR_METADATA_PER_ENTRY));
                let Some(item) = entries.next() else { break };
                let mut item = item?;
                count += 1;
                ensure!(count <= 10000, "Archive exceeds 10,000 entries");
                let kind = item.header().entry_type();
                ensure!(
                    kind.is_file() || kind.is_dir(),
                    "Archive links and special files are not supported"
                );
                let size = item.size();
                ensure!(!kind.is_dir() || size == 0, "Directory entry has a payload");
                let name = item
                    .path()?
                    .to_str()
                    .context("Archive filename is not UTF-8")?
                    .to_owned();
                // Root-directory headers are common in tar; they carry no output.
                if kind.is_dir() && matches!(name.as_str(), "." | "./") {
                    continue;
                }
                metadata_remaining.set(None);
                out.entry(&name, kind.is_dir(), Some(size), &mut item)?;
            }
            metadata_remaining.set(None);
            // tar ends before the gzip trailer: consume it to validate CRC/truncation.
            let mut gzip = archive.into_inner();
            let mut tail = [0u8; 8192];
            let mut extra = 0u64;
            loop {
                control.check()?;
                let n = gzip.read(&mut tail)?;
                if n == 0 {
                    break;
                }
                extra += n as u64;
                ensure!(
                    extra <= 1024 * 1024 && tail[..n].iter().all(|b| *b == 0),
                    "Unexpected data after tar end"
                );
            }
        }
        Format::Sevenz => {
            let mut archive =
                sevenz_rust2::ArchiveReader::open(&paths.archive, sevenz_rust2::Password::empty())?;
            archive.set_thread_count(2);
            let mut total = 0u64;
            ensure!(
                archive.archive().files.len() <= 10000,
                "Too many 7z entries"
            );
            for file in &archive.archive().files {
                total = total.checked_add(file.size).context("7z size overflow")?;
                ensure!(
                    total <= entry.max_unpacked_bytes,
                    "7z exceeds unpacked limit"
                );
                let unix_type = (file.windows_attributes >> 16) & 0xf000;
                ensure!(
                    !file.is_anti_item
                        && file.windows_attributes & 0x400 == 0
                        && matches!(unix_type, 0 | 0x8000 | 0x4000),
                    "7z links, anti-items and special files are refused"
                );
                archive_path(&file.name)?;
            }
            control.phase("Unpacking", 0, Some(total));
            control
                .progress
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .files_total = Some(
                archive
                    .archive()
                    .files
                    .iter()
                    .filter(|file| !file.is_directory)
                    .count(),
            );
            library.check_space(total)?;
            archive.for_each_entries(|file, input| {
                out.entry(&file.name, file.is_directory, Some(file.size), input)
                    .map_err(|e| sevenz_rust2::Error::Other(format!("{e:#}").into()))?;
                Ok(true)
            })?;
        }
    }
    ensure!(out.files > 0, "Archive contains no files");
    control.check()?;
    ensure!(
        !paths.ready.exists(),
        "Ready destination appeared during extraction"
    );
    // Publish the complete cache before ready/. Each entry is bound to the
    // extracted file identity, so a leftover cache from an aborted publish is inert.
    candidate_counts::save(&paths.dir.join(candidate_counts::CACHE_FILE), &out.counts)?;
    control.check()?;
    fs::rename(temp.path(), &paths.ready).context("Cannot publish unpacked directory")?;
    // TempDir drops its old, now absent name; only complete output is named ready.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_path_limit_counts_implicit_parents() {
        let mut paths = ArchivePaths::default();
        for i in 0..5000 {
            paths
                .register(Path::new(&format!("folder{i}/words.txt")), false)
                .unwrap();
        }
        // An explicit header for an existing parent creates no new output path.
        paths.register(Path::new("folder0"), true).unwrap();
        let error = paths.register(Path::new("extra.txt"), false).unwrap_err();
        assert!(error.to_string().contains("output paths"));
    }
}
