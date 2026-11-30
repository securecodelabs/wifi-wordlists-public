//! Exact byte-length histograms collected during extraction, without a second read.
use crate::{
    catalog::Wordlist,
    engine::Control,
    storage::{Library, write_json},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{File, Metadata},
    io::Read,
    path::Path,
    time::UNIX_EPOCH,
};

pub const CACHE_FILE: &str = ".wifi-wordlist-counts.json";
pub const SEMANTICS: &str = "wifi-byte-lines-v1";
pub type Records = BTreeMap<String, Value>;

// Keep this schema aligned with wifi-recovery-api/src/count_cache.rs.
pub fn fingerprint(meta: &Metadata) -> Option<Value> {
    if !meta.is_file() {
        return None;
    }
    let modified_ns = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .to_string();
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        json!({"platform":"unix", "device":meta.dev(), "inode":meta.ino(),
            "changed_seconds":meta.ctime(), "changed_nanoseconds":meta.ctime_nsec()})
    };
    #[cfg(windows)]
    let identity = {
        use std::os::windows::fs::MetadataExt;
        json!({"platform":"windows", "created":meta.creation_time(), "attributes":meta.file_attributes()})
    };
    #[cfg(not(any(unix, windows)))]
    let identity = Value::Null;
    Some(json!({"bytes":meta.len(),"modified_ns":modified_ns,"identity":identity}))
}

pub fn record(counter: Counter, meta: &Metadata) -> Result<Value> {
    Ok(
        json!({"fingerprint":fingerprint(meta).ok_or_else(||anyhow::anyhow!("Cannot identify counted file"))?,
        "length_counts":counter.lengths.to_vec(), "oversized_lines":counter.oversized,"utf16":counter.utf16}),
    )
}

pub fn save(path: &Path, files: &Records) -> Result<()> {
    write_json(
        path,
        &json!({"schema_version":2,"semantics":SEMANTICS,"files":files}),
    )
}

/// Explicit scan for existing installations. Cancellation never publishes partial counts.
pub fn scan(library: &Library, entry: &Wordlist, control: &Control) -> Result<()> {
    library.require_owned(entry)?;
    let root = library.paths(entry)?.ready;
    let files = library.ready_files(entry)?;
    ensure!(!files.is_empty(), "No installed files to count");
    let total = files.iter().try_fold(0u64, |sum, path| -> Result<u64> {
        sum.checked_add(path.metadata()?.len())
            .ok_or_else(|| anyhow::anyhow!("Source size overflow"))
    })?;
    control.phase("Counting candidates", 0, Some(total));
    control
        .progress
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .files_total = Some(files.len());
    let mut records = Records::new();
    let mut done = 0;
    let mut buffer = [0; 128 * 1024];
    for (index, path) in files.iter().enumerate() {
        control.check()?;
        let relative = path
            .strip_prefix(&root)?
            .to_string_lossy()
            .replace('\\', "/");
        control
            .progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .current_file = Some(relative.clone());
        let mut file = File::open(path)?;
        let before = fingerprint(&file.metadata()?);
        let mut counter = Counter::default();
        loop {
            control.check()?;
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            counter.update(&buffer[..n]);
            done += n as u64;
            ensure!(done <= total, "Wordlist changed while counting");
            control.update(done);
        }
        let after = file.metadata()?;
        ensure!(
            before.is_some()
                && before == fingerprint(&after)
                && before == fingerprint(&path.metadata()?),
            "Wordlist changed while counting"
        );
        records.insert(relative, record(counter.finish(), &after)?);
        control
            .progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .files_done = index + 1;
    }
    ensure!(done == total, "Wordlist changed while counting");
    control.check()?;
    save(&library.paths(entry)?.dir.join(CACHE_FILE), &records)
}

#[derive(Clone)]
pub struct Counter {
    pub lengths: [u64; 64],
    pub oversized: u64,
    pub utf16: bool,
    length: usize,
    prefix: [u8; 3],
    prefix_len: usize,
    last: u8,
    first: bool,
}
impl Default for Counter {
    fn default() -> Self {
        Self {
            lengths: [0; 64],
            oversized: 0,
            utf16: false,
            length: 0,
            prefix: [0; 3],
            prefix_len: 0,
            last: 0,
            first: true,
        }
    }
}
impl Counter {
    fn part(&mut self, bytes: &[u8]) {
        if self.first && self.prefix_len < 3 {
            let n = (3 - self.prefix_len).min(bytes.len());
            self.prefix[self.prefix_len..self.prefix_len + n].copy_from_slice(&bytes[..n]);
            self.prefix_len += n;
        }
        self.length = self.length.saturating_add(bytes.len()).min(68);
        if let Some(last) = bytes.last() {
            self.last = *last;
        }
    }
    fn line(&mut self) {
        let mut length = self.length;
        if length > 0 && self.last == b'\r' {
            length -= 1;
        }
        if self.first {
            self.utf16 =
                self.prefix_len >= 2 && matches!(&self.prefix[..2], [0xff, 0xfe] | [0xfe, 0xff]);
            if self.prefix_len == 3 && self.prefix == [0xef, 0xbb, 0xbf] {
                length -= 3;
            }
        }
        if length < 64 {
            self.lengths[length] += 1;
        } else {
            self.oversized += 1;
        }
        self.length = 0;
        self.last = 0;
        self.first = false;
    }
    pub fn update(&mut self, data: &[u8]) {
        let mut start = 0;
        for end in memchr::memchr_iter(b'\n', data) {
            self.part(&data[start..end]);
            self.line();
            start = end + 1;
        }
        self.part(&data[start..]);
    }
    pub fn finish(mut self) -> Self {
        if self.length > 0 {
            self.line();
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(data: &[u8]) -> ([u64; 64], u64) {
        let mut counts = [0; 64];
        let mut oversized = 0;
        for (index, line) in data.split_inclusive(|b| *b == b'\n').enumerate() {
            let word = line.strip_suffix(b"\n").unwrap_or(line);
            let word = word.strip_suffix(b"\r").unwrap_or(word);
            let word = if index == 0 {
                word.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(word)
            } else {
                word
            };
            if word.len() < 64 {
                counts[word.len()] += 1;
            } else {
                oversized += 1;
            }
        }
        (counts, oversized)
    }

    #[test]
    fn stream_counts_match_independent_parser_at_every_boundary() {
        let mut data = b"\xef\xbb\xbf\r\n\n\r\n".to_vec();
        for length in 0..=140 {
            data.extend(vec![b'x'; length]);
            data.extend_from_slice(if length % 2 == 0 { b"\r\n" } else { b"\n" });
        }
        data.extend_from_slice("\u{feff}žąsis雪\r\nlastword".as_bytes());
        let expected = reference(&data);
        for chunk in (1..=150).chain([128 * 1024]) {
            let mut counter = Counter::default();
            for piece in data.chunks(chunk) {
                counter.update(piece);
            }
            let counter = counter.finish();
            assert_eq!(
                (counter.lengths, counter.oversized),
                expected,
                "chunk={chunk}"
            );
            assert!(!counter.utf16);
        }
    }

    #[test]
    fn empty_unterminated_and_oversized_lines_use_bounded_state() {
        for data in [
            b"".as_slice(),
            b"\n",
            b"\r",
            b"\xef\xbb\xbf",
            b"\xef\xbb\xbf\r",
            b"abcdefgh",
            b"abcdefgh\n",
        ] {
            let mut counter = Counter::default();
            for byte in data {
                counter.update(&[*byte]);
            }
            let counter = counter.finish();
            assert_eq!((counter.lengths, counter.oversized), reference(data));
        }
        let mut counter = Counter::default();
        for _ in 0..256 {
            counter.update(&[b'x'; 128 * 1024]);
        }
        counter.update(b"\r\npassword\n");
        let counter = counter.finish();
        assert_eq!(counter.oversized, 1);
        assert_eq!(counter.lengths[8], 1);
    }

    #[test]
    fn utf16_is_marked_unsupported_only_at_the_file_start() {
        for bom in [[0xff, 0xfe], [0xfe, 0xff]] {
            let mut counter = Counter::default();
            counter.update(&bom[..1]);
            counter.update(&bom[1..]);
            assert!(counter.finish().utf16);
            let mut counter = Counter::default();
            counter.update(b"password\n");
            counter.update(&bom);
            assert!(!counter.finish().utf16);
        }
    }
}
