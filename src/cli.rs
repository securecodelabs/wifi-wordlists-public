use anyhow::{Context, Result, ensure};
use clap::{Args as ClapArgs, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::PathBuf,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};
use wifi_wordlists::{
    catalog::{Catalog, Wordlist},
    engine::{self, Action, Control},
    gpu_guide::GpuGuide,
    storage::{DeleteKind, Library, LocalState},
    ui::{self, App},
};

#[derive(Parser)]
#[command(
    version,
    about = "Console UI and scriptable CLI for managing local wordlists",
    after_help = "No command opens the arrow-key menu. Use COMMAND --help for options. Public v2 accepts canonical subcommands and named --id selectors only."
)]
pub struct Args {
    /// Catalog path (default: beside the executable, release share directory, then cwd).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Override storage for this invocation; relative paths use the current directory.
    #[arg(long, global = true)]
    storage_dir: Option<PathBuf>,
    /// Write one JSON result to stdout; ordinary progress is disabled unless --progress-json is selected.
    #[arg(long, global = true)]
    pub json: bool,
    /// Emit bounded JSON progress events to stderr; stdout remains one JSON result.
    #[arg(long, global = true, requires = "json", conflicts_with = "quiet")]
    progress_json: bool,
    /// Suppress progress; final results and errors are still reported.
    #[arg(long, global = true)]
    quiet: bool,
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Prepare explicit variants and register an immutable version, or preview without publishing.
    Prepare(crate::library_cli::PrepareArgs),
    /// Manage immutable wordlist versions, indexes and retained references.
    Library {
        #[command(subcommand)]
        command: crate::library_cli::LibraryCommand,
    },
    /// Open the interactive arrow-key menu.
    Tui,
    /// Validate the catalog without creating storage or accessing the network.
    Check,
    /// List wordlists, optionally filtering by text and local state.
    List {
        #[arg(long)]
        search: Option<String>,
        #[arg(long, value_enum)]
        state: Option<StateFilter>,
    },
    /// Show publisher, format, checksums, local status and paths for one wordlist.
    Info(Single),
    /// Explain wifi-gpu usage with actual paths for one unpacked wordlist.
    WifiGpu {
        #[command(flatten)]
        entry: Single,
        /// One-based index into the sorted ready-file list.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        file_index: u32,
        /// Capture input for the generated commands; otherwise show a placeholder.
        #[arg(long)]
        hashes: Option<PathBuf>,
        /// Override automatic sibling wifi-gpu/build/wifi-gpu.exe discovery.
        #[arg(long)]
        executable: Option<PathBuf>,
    },
    /// Show local paths, or list actual ready files for another program to consume.
    Paths {
        #[command(flatten)]
        entry: Single,
        #[arg(long)]
        ready_files: bool,
    },
    /// Download/resume selected entries. --all skips manual-only sources.
    Download {
        #[command(flatten)]
        selection: Selection,
        #[command(flatten)]
        batch: Batch,
        /// Unpack each download immediately after it succeeds.
        #[arg(long)]
        unpack_after: bool,
        /// Skip existing archives and (with --unpack-after) ready directories.
        #[arg(long)]
        skip_existing: bool,
    },
    /// Unpack selected archives into their ready directories.
    Unpack {
        #[command(flatten)]
        selection: Selection,
        #[command(flatten)]
        batch: Batch,
        #[arg(long)]
        skip_existing: bool,
    },
    /// Recheck selected archives against publisher checksums and saved fingerprints.
    Verify {
        #[command(flatten)]
        selection: Selection,
        #[command(flatten)]
        batch: Batch,
    },
    /// Scan installed files once and cache exact byte-length counts. Optional; jobs never require this scan.
    CountCandidates {
        #[command(flatten)]
        selection: Selection,
        #[command(flatten)]
        batch: Batch,
    },
    /// Import a copy of one local file; the source is preserved.
    Import {
        #[command(flatten)]
        entry: Single,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        unpack_after: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete managed data. --yes is required unless --dry-run is used.
    Delete {
        #[command(flatten)]
        selection: Selection,
        #[arg(long, value_enum)]
        kind: DeleteTarget,
        #[arg(long)]
        yes: bool,
        #[command(flatten)]
        batch: Batch,
    },
    /// Print the effective catalog (TOML, or JSON with --json).
    ConfigShow,
    /// Write a new default catalog; never overwrite an existing file.
    ConfigInit {
        #[arg(long)]
        output: PathBuf,
    },
    /// Open the selected catalog in the system editor.
    ConfigEdit,
    /// Open the local folder, or the publisher page with --source.
    Open {
        #[command(flatten)]
        entry: Single,
        #[arg(long)]
        source: bool,
    },
    /// Render a static text preview (no terminal or network required).
    Preview {
        #[arg(long, default_value_t = 120)]
        width: u16,
        #[arg(long, default_value_t = 40)]
        height: u16,
    },
}

#[derive(ClapArgs)]
struct Single {
    #[arg(long)]
    id: String,
}
impl Single {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(ClapArgs)]
#[group(required = true, multiple = false)]
struct Selection {
    /// Repeat --id or supply comma-separated IDs.
    #[arg(long = "id", value_delimiter = ',', conflicts_with = "all")]
    named_ids: Vec<String>,
    /// Select every catalog entry in catalog order.
    #[arg(long, conflicts_with = "named_ids")]
    all: bool,
}
impl Selection {
    fn resolve<'a>(&self, catalog: &'a Catalog) -> Result<Vec<&'a Wordlist>> {
        if self.all {
            return Ok(catalog.wordlists.iter().collect());
        }
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for id in &self.named_ids {
            let entry = find(catalog, id)?;
            if seen.insert(id) {
                result.push(entry);
            }
        }
        ensure!(!result.is_empty(), "Select at least one ID or use --all");
        Ok(result)
    }
}

#[derive(ClapArgs, Default)]
struct Batch {
    /// Continue to the next entry after an error; the exit status remains nonzero.
    #[arg(long)]
    continue_on_error: bool,
    /// Show the operations without creating files, downloading or deleting.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum DeleteTarget {
    Archive,
    Ready,
    All,
}
impl From<DeleteTarget> for DeleteKind {
    fn from(value: DeleteTarget) -> Self {
        match value {
            DeleteTarget::Archive => Self::Archive,
            DeleteTarget::Ready => Self::Ready,
            DeleteTarget::All => Self::All,
        }
    }
}
#[derive(Clone, Copy, ValueEnum)]
enum StateFilter {
    Ready,
    Downloaded,
    Partial,
    Missing,
    Manual,
}
impl StateFilter {
    fn label(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Downloaded => "downloaded",
            Self::Partial => "partial",
            Self::Missing => "missing",
            Self::Manual => "manual",
        }
    }
}

fn find<'a>(catalog: &'a Catalog, id: &str) -> Result<&'a Wordlist> {
    catalog
        .wordlists
        .iter()
        .find(|entry| entry.id == id)
        .with_context(|| format!("Unknown catalog ID: {id}; use list"))
}
fn default_config() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|app| {
            let directory = app.parent()?;
            let adjacent = directory.join("catalog.toml");
            let bundled = directory
                .parent()
                .map(|parent| parent.join("share/wifi-wordlists/catalog.toml"));
            std::iter::once(adjacent)
                .chain(bundled)
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| "catalog.toml".into())
}
fn emit(json_output: bool, value: Value, text: impl AsRef<str>) -> Result<()> {
    if json_output {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else if !text.as_ref().is_empty() {
        println!("{}", text.as_ref());
    }
    Ok(())
}
fn state_name(entry: &Wordlist, state: &LocalState) -> &'static str {
    if state.ready {
        "ready"
    } else if state.archive > 0 {
        "downloaded"
    } else if state.partial > 0 {
        "partial"
    } else if entry.url.is_none() {
        "manual"
    } else {
        "missing"
    }
}
fn entry_info(library: &Library, entry: &Wordlist) -> Result<Value> {
    let context = || format!("Catalog entry {}", entry.id);
    let p = library.paths(entry).with_context(context)?;
    let state = library.state(entry).with_context(context)?;
    Ok(
        json!({"entry":entry,"state":state_name(entry,&state),"archive_bytes":state.archive,"partial_bytes":state.partial,"ready":state.ready,"receipt":state.receipt,"paths":{"directory":p.dir,"archive":p.archive,"partial":p.partial,"ready":p.ready}}),
    )
}

pub fn run(args: Args) -> Result<u8> {
    if let Some(Commands::ConfigInit { output }) = &args.command {
        let output = std::path::absolute(output)?;
        ensure!(
            !output.exists(),
            "Refusing to overwrite {}",
            output.display()
        );
        let mut temp =
            tempfile::NamedTempFile::new_in(output.parent().context("Invalid output path")?)?;
        temp.write_all(include_bytes!("../catalog.toml"))?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&output).map_err(|e| e.error)?;
        emit(
            args.json,
            json!({"schema_version":2,"ok":true,"config":output}),
            format!("Created {}", output.display()),
        )?;
        return Ok(0);
    }
    let (mut catalog, config) = Catalog::load(&args.config.clone().unwrap_or_else(default_config))?;
    if let Some(storage) = &args.storage_dir {
        ensure!(
            !storage.as_os_str().is_empty(),
            "Storage directory is empty"
        );
        catalog.storage_dir = std::path::absolute(storage)?;
    }
    let Some(command) = args.command else {
        ensure!(
            !args.json && !args.quiet,
            "--json/--quiet require a CLI action; use --help"
        );
        ui::ensure_terminal()?;
        let (library, _lock) = Library::open(&catalog.storage_dir)?;
        ui::run(App::new(
            catalog,
            library,
            config,
            args.storage_dir.is_some(),
        ))?;
        return Ok(0);
    };
    let output = Output {
        progress_json: args.progress_json,
        json: args.json,
        quiet: args.quiet,
    };
    match command {
        Commands::Prepare(options) => {
            return crate::library_cli::run(
                &catalog,
                crate::library_cli::Operation::Prepare(options),
                args.json,
                args.progress_json,
                args.quiet,
            );
        }
        Commands::Library { command } => {
            return crate::library_cli::run(
                &catalog,
                crate::library_cli::Operation::Library(command),
                args.json,
                args.progress_json,
                args.quiet,
            );
        }
        Commands::Check => emit(
            args.json,
            json!({"schema_version":2,"ok":true,"entries":catalog.wordlists.len(),"config":config,"storage_dir":catalog.storage_dir}),
            format!(
                "Valid catalog: {} entries; library {}",
                catalog.wordlists.len(),
                catalog.storage_dir.display()
            ),
        )?,
        Commands::ConfigShow => emit(
            args.json,
            json!({"schema_version":2,"ok":true,"config":config,"catalog":catalog}),
            toml::to_string_pretty(&catalog)?,
        )?,
        Commands::ConfigEdit => {
            ui::edit_config(&config)?;
            emit(
                args.json,
                json!({"schema_version":2,"ok":true,"config":config}),
                "Opened configuration editor",
            )?;
        }
        Commands::Download {
            selection,
            batch,
            unpack_after,
            skip_existing,
        } => {
            let entries = selection.resolve(&catalog)?;
            let mut actions = vec![Action::Download];
            if unpack_after {
                actions.push(Action::Unpack);
            }
            return execute(
                &catalog,
                entries,
                actions,
                batch,
                skip_existing,
                selection.all,
                output,
            );
        }
        Commands::Unpack {
            selection,
            batch,
            skip_existing,
        } => {
            return execute(
                &catalog,
                selection.resolve(&catalog)?,
                vec![Action::Unpack],
                batch,
                skip_existing,
                false,
                output,
            );
        }
        Commands::Verify { selection, batch } => {
            return execute(
                &catalog,
                selection.resolve(&catalog)?,
                vec![Action::Verify],
                batch,
                false,
                false,
                output,
            );
        }
        Commands::CountCandidates { selection, batch } => {
            return execute(
                &catalog,
                selection.resolve(&catalog)?,
                vec![Action::CountCandidates],
                batch,
                false,
                false,
                output,
            );
        }
        Commands::Import {
            entry,
            file,
            unpack_after,
            dry_run,
        } => {
            let mut actions = vec![Action::Import(file)];
            if unpack_after {
                actions.push(Action::Unpack);
            }
            return execute(
                &catalog,
                vec![find(&catalog, entry.id())?],
                actions,
                Batch {
                    dry_run,
                    ..Batch::default()
                },
                false,
                false,
                output,
            );
        }
        Commands::Delete {
            selection,
            kind,
            yes,
            batch,
        } => {
            ensure!(
                yes || batch.dry_run,
                "Deletion requires --yes (or --dry-run to preview)"
            );
            return execute(
                &catalog,
                selection.resolve(&catalog)?,
                vec![Action::Delete(kind.into())],
                batch,
                false,
                false,
                output,
            );
        }
        command => {
            // Validate requests before opening (and potentially creating) storage.
            match &command {
                Commands::Info(entry)
                | Commands::Paths { entry, .. }
                | Commands::WifiGpu { entry, .. }
                | Commands::Open { entry, .. } => {
                    find(&catalog, entry.id())?;
                }
                Commands::Tui => {
                    ensure!(
                        !args.json && !args.quiet,
                        "--json/--quiet apply to CLI actions, not tui"
                    );
                    ui::ensure_terminal()?;
                }
                Commands::Preview { width, height } => {
                    ensure!(!args.json, "preview produces terminal text; omit --json");
                    ensure!(
                        (40..=240).contains(width) && (10..=100).contains(height),
                        "Preview size outside supported range"
                    );
                }
                _ => (),
            }
            let (library, _lock) = Library::open(&catalog.storage_dir)?;
            match command {
                Commands::List { search, state } => {
                    let mut values = Vec::new();
                    let mut text = Vec::new();
                    for entry in &catalog.wordlists {
                        if search.as_ref().is_some_and(|s| {
                            !format!("{} {} {}", entry.id, entry.name, entry.category)
                                .to_lowercase()
                                .contains(&s.to_lowercase())
                        }) {
                            continue;
                        }
                        let info = entry_info(&library, entry)?;
                        let name = info["state"].as_str().unwrap();
                        if state.is_some_and(|s| s.label() != name) {
                            continue;
                        }
                        text.push(format!("{:<28} {:<12} {}", entry.id, name, entry.name));
                        values.push(info);
                    }
                    emit(
                        args.json,
                        json!({"schema_version":2,"ok":true,"entries":values}),
                        text.join("\n"),
                    )?;
                }
                Commands::Info(entry) => {
                    let entry = find(&catalog, entry.id())?;
                    let info = entry_info(&library, entry)?;
                    let p = library.paths(entry)?;
                    emit(
                        args.json,
                        json!({"schema_version":2,"ok":true,"info":info}),
                        format!(
                            "{} ({})\n{}\nState: {}\nFormat: {:?}\nPublisher: {}\nDownload: {}\nIntegrity: {}\nArchive: {}\nReady: {}",
                            entry.name,
                            entry.id,
                            entry.description,
                            info["state"].as_str().unwrap(),
                            entry.format,
                            entry.source_page,
                            entry.url.as_deref().unwrap_or("manual import"),
                            entry.checksum_label(),
                            p.archive.display(),
                            p.ready.display()
                        ),
                    )?;
                }
                Commands::Paths { entry, ready_files } => {
                    let entry = find(&catalog, entry.id())?;
                    let p = library.paths(entry)?;
                    if ready_files {
                        let files = library.ready_files(entry)?;
                        emit(
                            args.json,
                            json!({"schema_version":2,"ok":true,"id":entry.id,"files":files}),
                            files
                                .iter()
                                .map(|p| p.display().to_string())
                                .collect::<Vec<_>>()
                                .join("\n"),
                        )?;
                    } else {
                        emit(
                            args.json,
                            json!({"schema_version":2,"ok":true,"id":entry.id,"directory":p.dir,"archive":p.archive,"partial":p.partial,"ready":p.ready}),
                            format!(
                                "Directory: {}\nArchive: {}\nPartial: {}\nReady: {}",
                                p.dir.display(),
                                p.archive.display(),
                                p.partial.display(),
                                p.ready.display()
                            ),
                        )?;
                    }
                }
                Commands::WifiGpu {
                    entry,
                    file_index,
                    hashes,
                    executable,
                } => {
                    let entry = find(&catalog, entry.id())?;
                    let guide = GpuGuide::load(
                        &library,
                        entry,
                        &config,
                        executable.as_deref(),
                        hashes.as_deref(),
                    )?;
                    let text = guide.text(file_index as usize - 1)?;
                    emit(
                        args.json,
                        json!({"schema_version":2,"ok":true,"guide":guide,"file_index":file_index,"text":text}),
                        &text,
                    )?;
                }
                Commands::Open { entry, source } => {
                    let entry = find(&catalog, entry.id())?;
                    let location = if source {
                        entry.source_page.clone()
                    } else {
                        let p = library.paths(entry)?;
                        let folder = if p.ready.is_dir() { p.ready } else { p.dir };
                        ensure!(folder.is_dir(), "No local files yet");
                        folder.display().to_string()
                    };
                    ui::open_location(&location, !source)?;
                    emit(
                        args.json,
                        json!({"schema_version":2,"ok":true,"opened":location}),
                        format!("Opened {location}"),
                    )?;
                }
                Commands::Tui => {
                    ui::run(App::new(
                        catalog,
                        library,
                        config,
                        args.storage_dir.is_some(),
                    ))?;
                }
                Commands::Preview { width, height } => {
                    let mut app = App::new(catalog, library, config, args.storage_dir.is_some());
                    let mut terminal =
                        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))?;
                    terminal.draw(|f| app.render(f))?;
                    for y in 0..height {
                        let line: String = (0..width)
                            .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                            .collect();
                        println!("{}", line.trim_end());
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    Ok(0)
}

#[derive(Clone, Copy)]
struct Output {
    progress_json: bool,
    json: bool,
    quiet: bool,
}

fn execute(
    catalog: &Catalog,
    entries: Vec<&Wordlist>,
    actions: Vec<Action>,
    batch: Batch,
    skip_existing: bool,
    skip_manual: bool,
    output: Output,
) -> Result<u8> {
    let (library, _lock) = if batch.dry_run {
        (
            Library {
                root: catalog.storage_dir.clone(),
            },
            None,
        )
    } else {
        let (lib, lock) = Library::open(&catalog.storage_dir)?;
        (lib, Some(lock))
    };
    let control = Control::default();
    control.watch_parent();
    let signal = control.cancel.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))
        .context("Cannot install Ctrl+C handler")?;
    let mut results = Vec::new();
    let mut failed = false;
    let mut processed = 0;
    for entry in &entries {
        if control.cancel.load(Ordering::Relaxed) {
            break;
        }
        processed += 1;
        let mut entry_failed = false;
        for action in &actions {
            if control.cancel.load(Ordering::Relaxed) {
                break;
            }
            let outcome = (|| -> Result<(&'static str, String)> {
                let skip =
                    if skip_manual && entry.url.is_none() && matches!(action, Action::Download) {
                        Some("Manual-only source; use import")
                    } else if skip_existing {
                        let p = library.paths(entry)?;
                        match action {
                            // A dictionary is a paired input: an existing .dic does
                            // not imply its pinned affix/license downloads finished.
                            Action::Download if p.archive.try_exists()? => {
                                let metadata = fs::metadata(&p.archive)?;
                                ensure!(
                                    metadata.is_file() && metadata.len() > 0,
                                    "Cannot skip an empty or non-file archive: {}",
                                    p.archive.display()
                                );
                                if entry.dictionary.is_none() {
                                    Some("Archive already exists; not reverified")
                                } else {
                                    None
                                }
                            }
                            Action::Unpack if p.ready.try_exists()? => {
                                ensure!(
                                    p.ready.is_dir(),
                                    "Cannot skip a non-directory ready path: {}",
                                    p.ready.display()
                                );
                                Some("Ready files already exist; not reverified")
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                if let Some(message) = skip {
                    return Ok(("skipped", message.into()));
                }
                ensure!(
                    !matches!(action, Action::Download) || entry.url.is_some(),
                    "Manual-only source; use import"
                );
                if batch.dry_run {
                    return Ok((
                        "planned",
                        format!("Would {} {}", action.label().to_lowercase(), entry.name),
                    ));
                }
                Ok(("ok", run_job(&library, entry, action, &control, output)?))
            })();
            let (status, message) = match outcome {
                Ok(result) => result,
                Err(error) => {
                    entry_failed = true;
                    failed = true;
                    (
                        if control.cancel.load(Ordering::Relaxed) {
                            "cancelled"
                        } else {
                            "error"
                        },
                        format!("{error:#}"),
                    )
                }
            };
            let mut result = json!({"id":entry.id,"action":action.label().to_lowercase(),"status":status,"message":message});
            if let Action::Delete(kind) = action {
                result["kind"] = json!(match kind {
                    DeleteKind::Archive => "archive",
                    DeleteKind::Ready => "ready",
                    DeleteKind::All => "all",
                });
            }
            if !output.json {
                println!(
                    "{} {} [{}]: {}",
                    entry.id,
                    action.label(),
                    result["status"].as_str().unwrap(),
                    result["message"].as_str().unwrap()
                );
            }
            results.push(result);
            if entry_failed
                || (skip_manual && entry.url.is_none() && matches!(action, Action::Download))
            {
                break;
            }
        }
        if entry_failed && !batch.continue_on_error {
            break;
        }
    }
    let cancelled = control.cancel.load(Ordering::Relaxed);
    if output.json {
        emit(
            true,
            json!({"schema_version":2,"ok":!failed&&!cancelled,"cancelled":cancelled,"dry_run":batch.dry_run,"selected":entries.len(),"processed":processed,"results":results}),
            "",
        )?;
    }
    Ok(if cancelled {
        130
    } else if failed {
        1
    } else {
        0
    })
}

fn run_job(
    library: &Library,
    entry: &Wordlist,
    action: &Action,
    control: &Control,
    output: Output,
) -> Result<String> {
    let library = library.clone();
    let entry = entry.clone();
    let action = action.clone();
    let worker_control = control.clone();
    let worker = thread::spawn(move || engine::run(&library, &entry, &action, &worker_control));
    let mut last = Instant::now();
    while !worker.is_finished() {
        thread::sleep(Duration::from_millis(50));
        if output.progress_json && last.elapsed() >= Duration::from_millis(500) {
            emit_progress(control);
            last = Instant::now();
        } else if !output.quiet && !output.json && last.elapsed() >= Duration::from_millis(500) {
            let p = control
                .progress
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            eprintln!(
                "{}: {} / {}",
                p.phase,
                ui::bytes(p.done),
                p.total.map(ui::bytes).unwrap_or_else(|| "unknown".into())
            );
            last = Instant::now();
        }
    }
    if output.progress_json {
        emit_progress(control);
    }
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Worker panicked"))?
}

fn emit_progress(control: &Control) {
    let completed: Vec<_> = control
        .completed_phases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .drain(..)
        .collect();
    for progress in completed {
        emit_progress_snapshot(&progress);
    }
    let p = control
        .progress
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    emit_progress_snapshot(&p);
}
fn emit_progress_snapshot(p: &engine::Progress) {
    // A separate stream preserves the existing stdout contract for CLI consumers.
    eprintln!(
        "{}",
        json!({"type":"progress", "schema_version":2,
        "phase":p.phase, "done":p.done, "total":p.total, "unit":"bytes",
        "total_estimated":p.total_estimated, "bytes_per_second":p.rate(),
        "elapsed_seconds":p.started.elapsed().as_secs_f64(), "idle_seconds":p.last_changed.elapsed().as_secs_f64(), "resumed_bytes":p.initial,
        "current_file":p.current_file.as_deref().map(|s|s.chars().take(512).collect::<String>()),
        "files_done":p.files_done, "files_total":p.files_total})
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    #[test]
    fn clap_definition_is_consistent() {
        Args::command().debug_assert();
    }
    #[test]
    fn canonical_subcommand_forms_parse() {
        for action in [
            "download", "download", "unpack", "unpack", "verify", "verify",
        ] {
            assert!(
                Args::try_parse_from(["app", action, "--id", "one,two", "--dry-run", "--json"])
                    .is_ok(),
                "{action}"
            );
        }
        assert!(Args::try_parse_from(["app", "download", "--all", "--unpack-after"]).is_ok());
        assert!(Args::try_parse_from(["app", "download", "--all", "--id", "one"]).is_err());
        assert!(Args::try_parse_from(["app", "download"]).is_err());
        assert!(
            Args::try_parse_from(["app", "import", "--id", "one", "--file", "words.txt"]).is_ok()
        );
    }
}
