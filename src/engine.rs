use crate::{
    catalog::Wordlist,
    storage::{DeleteKind, Library, Receipt, open_regular, write_json},
};
use anyhow::{Context, Result, ensure};
use md5::Md5;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone, Debug)]
pub enum Action {
    Download,
    Unpack,
    Verify,
    CountCandidates,
    Import(PathBuf),
    Delete(DeleteKind),
}
impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Download => "Download",
            Self::Unpack => "Unpack",
            Self::Verify => "Verify",
            Self::CountCandidates => "Count candidates",
            Self::Import(_) => "Import",
            Self::Delete(_) => "Delete",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub phase: String,
    pub done: u64,
    pub total: Option<u64>,
    pub started: Instant,
    pub initial: u64,
    pub total_estimated: bool,
    pub current_file: Option<String>,
    pub files_done: usize,
    pub files_total: Option<usize>,
    pub last_changed: Instant,
    pub entries: Option<EntryProgress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EntryProgress {
    pub done: u64,
    pub total: u64,
}
impl Default for Progress {
    fn default() -> Self {
        Self {
            phase: "Waiting".into(),
            done: 0,
            total: None,
            started: Instant::now(),
            initial: 0,
            total_estimated: false,
            current_file: None,
            files_done: 0,
            files_total: None,
            last_changed: Instant::now(),
            entries: None,
        }
    }
}
impl Progress {
    pub fn rate(&self) -> f64 {
        self.done.saturating_sub(self.initial) as f64
            / self.started.elapsed().as_secs_f64().max(0.001)
    }
}

#[derive(Clone, Default)]
pub struct Control {
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<Mutex<Progress>>,
    pub completed_phases: Arc<Mutex<std::collections::VecDeque<Progress>>>,
}
impl Control {
    /// The API guardian owns stdin. EOF requests the same cooperative stop as Ctrl+C.
    pub fn watch_parent(&self) {
        if std::env::var_os("WIFI_RECOVERY_PARENT_PIPE").is_some() {
            let cancel = self.cancel.clone();
            std::thread::spawn(move || {
                use std::io::Read;
                let _ = std::io::stdin().read(&mut [0_u8]);
                cancel.store(true, Ordering::Relaxed);
            });
        }
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.cancel.load(Ordering::Relaxed),
            "Cancelled; an interrupted download can be resumed"
        );
        Ok(())
    }
    pub fn phase(&self, phase: &str, initial: u64, total: Option<u64>) {
        let mut progress = self.progress.lock().unwrap_or_else(|p| p.into_inner());
        if progress.phase != "Waiting" {
            let mut completed = self
                .completed_phases
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if completed.len() == 16 {
                completed.pop_front();
            }
            completed.push_back(progress.clone());
        }
        *progress = Progress {
            phase: phase.into(),
            done: initial,
            total,
            initial,
            total_estimated: false,
            current_file: None,
            files_done: 0,
            files_total: None,
            last_changed: Instant::now(),
            entries: None,
            started: Instant::now(),
        };
    }
    pub fn update(&self, done: u64) {
        let mut progress = self.progress.lock().unwrap_or_else(|p| p.into_inner());
        if progress.done != done {
            progress.last_changed = Instant::now();
        }
        progress.done = done;
    }

    pub fn entries(&self, done: u64, total: u64) {
        let mut progress = self.progress.lock().unwrap_or_else(|p| p.into_inner());
        let entries = Some(EntryProgress { done, total });
        if progress.entries != entries {
            progress.last_changed = Instant::now();
            progress.entries = entries;
        }
    }
}

pub fn run(
    library: &Library,
    entry: &Wordlist,
    action: &Action,
    control: &Control,
) -> Result<String> {
    control.check()?;
    let paths = library.paths(entry)?;
    if matches!(action, Action::Download | Action::Import(_)) {
        library.prepare(entry)?;
    }
    match action {
        Action::Download => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            if entry.dictionary.is_some() && paths.archive.exists() {
                ensure!(
                    crate::versions::file_hash(&paths.archive, control)?
                        .eq_ignore_ascii_case(entry.sha256.as_deref().unwrap_or("")),
                    "Dictionary source checksum mismatch"
                );
            } else {
                runtime.block_on(crate::download::download(library, entry, control))?;
            }
            crate::dictionary::download_sources(library, entry, control)?;
            Ok(format!("Downloaded {}", entry.name))
        }
        Action::Unpack => {
            ensure!(
                entry.dictionary.is_none(),
                "Hunspell sources require explicit prepare; unpack does not generate dictionary forms"
            );
            crate::unpack::unpack(library, entry, control)?;
            Ok(format!("Ready: {}", paths.ready.display()))
        }
        Action::Verify => {
            let receipt = verify(library, entry, control)?;
            if entry.dictionary.is_some() {
                crate::dictionary::inputs(library, entry, control)?;
            }
            Ok(format!("{}: {}", entry.name, receipt.verification))
        }
        Action::CountCandidates => {
            crate::candidate_counts::scan(library, entry, control)?;
            Ok(format!("Cached exact candidate counts for {}", entry.name))
        }
        Action::Import(source) => {
            ensure!(
                !paths.archive.exists(),
                "Archive already exists; delete it explicitly before importing another"
            );
            let mut input = open_regular(source).context("Cannot open import file")?;
            let length = input.metadata()?.len();
            ensure!(
                input.metadata()?.is_file() && length > 0 && length <= entry.max_download_bytes,
                "Import must be a nonempty file within the download limit"
            );
            library.check_space(length)?;
            control.phase("Importing", 0, Some(length));
            let mut temp = tempfile::NamedTempFile::new_in(&paths.dir)?;
            copy_stream(&mut input, &mut temp, entry.max_download_bytes, control, 0)?;
            temp.as_file().sync_all()?;
            let receipt = hash_file(temp.path(), entry, "Local import", control)?;
            control.check()?;
            temp.persist_noclobber(&paths.archive)
                .map_err(|e| e.error)?;
            write_json(&paths.receipt, &receipt)?;
            Ok("Imported a copy; original file unchanged".into())
        }
        Action::Delete(kind) => {
            control.phase("Deleting", 0, None);
            library.delete(entry, *kind)?;
            Ok(format!("Deleted selected local data for {}", entry.name))
        }
    }
}

pub fn copy_stream(
    input: &mut dyn Read,
    output: &mut dyn Write,
    limit: u64,
    control: &Control,
    initial: u64,
) -> Result<u64> {
    let mut buffer = [0u8; 128 * 1024];
    let mut done = initial;
    loop {
        control.check()?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        done = done.checked_add(n as u64).context("Size overflow")?;
        ensure!(done <= limit, "Configured byte limit exceeded");
        output.write_all(&buffer[..n])?;
        control.update(done);
    }
    Ok(done)
}

pub fn hash_file(
    path: &Path,
    entry: &Wordlist,
    source: &str,
    control: &Control,
) -> Result<Receipt> {
    control.check()?;
    let mut file = open_regular(path)?;
    let length = file.metadata()?.len();
    ensure!(
        length > 0 && length <= entry.max_download_bytes,
        "Empty file or download size limit exceeded"
    );
    control.phase("Verifying archive", 0, Some(length));
    let mut sha = Sha256::new();
    let mut md5 = Md5::new();
    let mut done = 0;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        control.check()?;
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if done == 0 {
            let prefix = String::from_utf8_lossy(&buffer[..n.min(512)])
                .trim_start()
                .to_ascii_lowercase();
            ensure!(
                !prefix.starts_with("<!doctype html") && !prefix.starts_with("<html"),
                "The download is an HTML page, not a wordlist/archive"
            );
        }
        done += n as u64;
        ensure!(done <= entry.max_download_bytes, "File grew beyond limit");
        sha.update(&buffer[..n]);
        md5.update(&buffer[..n]);
        control.update(done);
    }
    ensure!(done == length, "File changed during verification");
    let sha256 = format!("{:x}", sha.finalize());
    let md5 = format!("{:x}", md5.finalize());
    if let Some(expected) = &entry.sha256 {
        ensure!(sha256.eq_ignore_ascii_case(expected), "SHA-256 mismatch");
    }
    if let Some(expected) = &entry.md5 {
        ensure!(md5.eq_ignore_ascii_case(expected), "MD5 mismatch");
    }
    Ok(Receipt {
        bytes: done,
        sha256,
        md5,
        verification: entry.checksum_label().into(),
        source: source.into(),
    })
}

pub fn verify(library: &Library, entry: &Wordlist, control: &Control) -> Result<Receipt> {
    library.require_owned(entry)?;
    let paths = library.paths(entry)?;
    let previous = library.state(entry)?.receipt;
    let source = previous
        .as_ref()
        .map(|r| r.source.as_str())
        .unwrap_or("Existing archive (original source unknown)");
    let receipt = hash_file(&paths.archive, entry, source, control)?;
    if let Some(old) = previous {
        ensure!(
            receipt.bytes == old.bytes && receipt.sha256.eq_ignore_ascii_case(&old.sha256),
            "Archive changed since the recorded download/import"
        );
    }
    write_json(&paths.receipt, &receipt)?;
    Ok(receipt)
}
