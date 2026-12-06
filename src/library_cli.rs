use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};
use wifi_wordlists::{
    catalog::Catalog, dictionary, engine::Control, preparation, storage::Library, substitutions,
    versions,
};

const MAX_BYTES: u64 = 256 * 1024 * 1024 * 1024;

#[derive(Args)]
pub struct PrepareArgs {
    /// Pinned dictionary catalog ID; download it explicitly first.
    #[arg(long, required_unless_present = "file", conflicts_with = "file")]
    id: Option<String>,
    /// Local UTF-8 wordlist, or .dic when --affix is supplied.
    #[arg(long, conflicts_with = "id", requires = "license")]
    file: Option<PathBuf>,
    #[arg(long, requires = "file")]
    affix: Option<PathBuf>,
    /// Ordered case choices, comma-separated or repeated; no duplicates. Capitalize uppercases the first character and lowercases the rest.
    #[arg(long, value_delimiter = ',', required = true, value_parser=["original","lower","capitalize","upper"])]
    case: Vec<String>,
    /// After casing: original keeps native spelling; ascii maps Lithuanian letters (skipping unmapped non-ASCII); both keeps both.
    #[arg(long, value_parser=["original","ascii","both"], required=true)]
    transliteration: String,
    /// Keep plain forms after casing/transliteration and add one combined leet variant: a/A=4, e/E=3, i/I=1, o/O=0, s/S=5, t/T=7.
    #[arg(long, conflicts_with = "substitute")]
    leet: bool,
    /// Repeatable, case-sensitive ASCII letter=character; all replacements apply together.
    #[arg(long, action = clap::ArgAction::Append)]
    substitute: Vec<String>,
    /// Positive UTF-8 byte cap on transformed words; omitted means no cap. No minimum or final-password filter.
    #[arg(long)]
    max_word_bytes: Option<usize>,
    #[arg(long, default_value_t=MAX_BYTES)]
    max_output_bytes: u64,
    /// Produce exact counts/samples without publishing a version or exports.
    #[arg(long, conflicts_with_all=["output","manifest","overwrite"])]
    preview: bool,
    /// Optional explicit text export, in addition to the registered library version.
    #[arg(long, requires = "manifest")]
    output: Option<PathBuf>,
    #[arg(long, requires = "output")]
    manifest: Option<PathBuf>,
    #[arg(long, requires = "output")]
    overwrite: bool,
    /// License/provenance for custom local input; catalog entries use their pinned license.
    #[arg(long, requires = "file")]
    license: Option<String>,
}

#[derive(Subcommand)]
pub enum LibraryCommand {
    /// Register a copy once, preserving its bytes and source file.
    Import {
        #[arg(long)]
        file: PathBuf,
        #[arg(long, default_value = "local-file")]
        source: String,
        #[arg(long)]
        license: String,
        #[arg(long, value_parser=["text","hex"], default_value="text")]
        format: String,
        #[arg(long, default_value_t=MAX_BYTES)]
        max_bytes: u64,
    },
    List,
    Info {
        #[arg(long)]
        id: String,
    },
    Verify {
        #[arg(long)]
        id: String,
    },
    Sample {
        #[arg(long)]
        id: String,
        #[arg(long, default_value_t = 0)]
        offset: u64,
        #[arg(long, default_value_t = 10)]
        count: u32,
    },
    Retain {
        #[arg(long)]
        id: String,
        #[arg(long)]
        reference: String,
    },
    Release {
        #[arg(long)]
        id: String,
        #[arg(long)]
        reference: String,
    },
    Delete {
        #[arg(long)]
        id: String,
        #[arg(long)]
        yes: bool,
    },
}

pub enum Operation {
    Prepare(PrepareArgs),
    Library(LibraryCommand),
}

fn wordlist_path(library: &Library, id: &str) -> Result<String> {
    let path = versions::directory(library, id)?.join("words.txt");
    let text = path
        .to_str()
        .context("Wordlist path is not valid Unicode")?;
    // Rust canonicalizes Windows paths to a verbatim prefix. Return the ordinary
    // drive/UNC spelling accepted by native consumers and command-line examples.
    Ok(if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(text).to_owned()
    })
}

fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_uppercase())
    }
    #[cfg(not(windows))]
    {
        path.to_owned()
    }
}

fn export_destination(library: &Library, path: &Path, overwrite: bool) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let name = absolute.file_name().context("Invalid export filename")?;
    wifi_wordlists::catalog::safe_component(
        name.to_str().context("Export filename is not Unicode")?,
    )?;
    // Resolve existing parent directories, including .. and symlink/junction aliases.
    // The destination may not exist yet; its parent must exist before preparation.
    let parent = absolute
        .parent()
        .context("Invalid export path")?
        .canonicalize()?;
    let destination = parent.join(name);
    wifi_wordlists::storage::reject_link(&destination)?;
    let destination = if destination.try_exists()? {
        destination.canonicalize()?
    } else {
        destination
    };
    ensure!(
        !path_key(&destination).starts_with(path_key(&library.root)),
        "Exports must be outside managed library storage"
    );
    if destination.try_exists()? {
        ensure!(
            destination.is_file(),
            "Export destination is not a regular file"
        );
        ensure!(
            overwrite,
            "Export already exists; use --overwrite explicitly"
        );
    }
    Ok(destination)
}

fn export_destinations(
    library: &Library,
    output: &Path,
    manifest: &Path,
    overwrite: bool,
) -> Result<(PathBuf, PathBuf)> {
    let output = export_destination(library, output, overwrite)?;
    let manifest = export_destination(library, manifest, overwrite)?;
    ensure!(
        path_key(&output) != path_key(&manifest),
        "Output and manifest paths must differ"
    );
    Ok((output, manifest))
}

fn stage_export(
    mut input: impl Read,
    size: u64,
    destination: &Path,
    control: &Control,
) -> Result<tempfile::NamedTempFile> {
    control.check()?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(destination.parent().context("Invalid export path")?)?;
    let copied = wifi_wordlists::engine::copy_stream(&mut input, &mut temporary, size, control, 0)?;
    ensure!(copied == size, "Export source changed while copying");
    temporary.as_file().sync_all()?;
    control.check()?;
    Ok(temporary)
}

fn publish_export(
    temporary: tempfile::NamedTempFile,
    destination: &Path,
    overwrite: bool,
) -> Result<()> {
    if overwrite {
        temporary.persist(destination).map_err(|e| e.error)?;
    } else {
        temporary
            .persist_noclobber(destination)
            .map_err(|e| e.error)?;
    }
    Ok(())
}

fn export_pair(
    library: &Library,
    source: &Path,
    output: &Path,
    manifest: &Path,
    overwrite: bool,
    control: &Control,
) -> Result<()> {
    let (output, manifest) = export_destinations(library, output, manifest, overwrite)?;
    let _locks = crate::output_lock::OutputLocks::acquire([output.as_path(), manifest.as_path()])?;
    export_destinations(library, &output, &manifest, overwrite)?;
    let words = fs::File::open(source.join("words.txt"))?;
    let size = words.metadata()?.len();
    control.phase("Export wordlist", 0, Some(size));
    let words = stage_export(words, size, &output, control)?;
    let metadata = fs::File::open(source.join("manifest.json"))?;
    let size = metadata.metadata()?.len();
    control.phase("Export manifest", 0, Some(size));
    let metadata = stage_export(metadata, size, &manifest, control)?;
    // Stage both files before the publication boundary. Cancellation during either
    // copy leaves both prior exports intact. Once publication starts, finish the pair.
    export_destinations(library, &output, &manifest, overwrite)?;
    control.check()?;
    publish_export(words, &output, overwrite)?;
    publish_export(metadata, &manifest, overwrite)?;
    Ok(())
}

fn prepare(
    catalog: &Catalog,
    library: &Library,
    args: PrepareArgs,
    control: &Control,
) -> Result<Value> {
    let options = preparation::Options {
        case: args.case,
        transliteration: args.transliteration,
        max_word_bytes: args.max_word_bytes,
        max_output_bytes: args.max_output_bytes,
        substitutions: substitutions::resolve(args.leet, &args.substitute)?,
    };
    options.validate()?;
    if let (Some(output), Some(manifest)) = (&args.output, &args.manifest) {
        export_destinations(library, output, manifest, args.overwrite)?;
    }
    let (source, affix, provenance) = if let Some(id) = &args.id {
        let entry = catalog
            .wordlists
            .iter()
            .find(|e| &e.id == id)
            .context("Unknown dictionary catalog ID")?;
        let (source, affix, provenance) = dictionary::inputs(library, entry, control)?;
        (source, Some(affix), provenance)
    } else {
        let license = args.license.context("Custom input requires --license")?;
        ensure!(!license.trim().is_empty(), "License must not be empty");
        (
            args.file.context("Missing preparation input")?,
            args.affix,
            json!({"license":license}),
        )
    };
    let prepared = preparation::prepare(
        library,
        &source,
        affix.as_deref(),
        &options,
        provenance,
        control,
    )?;
    if args.preview {
        return Ok(
            json!({"preview":true,"statistics":prepared.statistics,"provenance":prepared.provenance}),
        );
    }
    let manifest = versions::register(
        library,
        &prepared.temporary.path().join("words.txt"),
        "text",
        prepared.provenance,
        options.max_output_bytes,
        control,
    )?;
    if let (Some(output), Some(manifest_path)) = (args.output, args.manifest) {
        let dir = versions::directory(library, &manifest.id)?;
        export_pair(
            library,
            &dir,
            &output,
            &manifest_path,
            args.overwrite,
            control,
        )?;
    }
    Ok(
        json!({"preview":false,"statistics":prepared.statistics,"manifest":manifest,"path":wordlist_path(library,&manifest.id)?}),
    )
}

fn execute(
    catalog: &Catalog,
    library: &Library,
    operation: Operation,
    control: &Control,
) -> Result<Value> {
    let Operation::Library(command) = operation else {
        if let Operation::Prepare(args) = operation {
            return prepare(catalog, library, args, control);
        }
        unreachable!()
    };
    match command {
        LibraryCommand::Import {
            file,
            source,
            license,
            format,
            max_bytes,
        } => {
            ensure!(
                !license.trim().is_empty() && !source.trim().is_empty(),
                "Source and license must not be empty"
            );
            let manifest = versions::register(
                library,
                &file,
                &format,
                json!({"source":source,"license":license}),
                max_bytes,
                control,
            )?;
            Ok(json!({"manifest":manifest,"path":wordlist_path(library,&manifest.id)?}))
        }
        LibraryCommand::List => Ok(
            json!({"versions":versions::list(library)?,"available_bytes":fs2::available_space(&library.root)?}),
        ),
        LibraryCommand::Info { id } => Ok(
            json!({"manifest":versions::info(library,&id)?,"references":versions::references(library,&id)?,"path":wordlist_path(library,&id)?}),
        ),
        LibraryCommand::Verify { id } => {
            Ok(json!({"manifest":versions::verify(library,&id,control)?,"verified":true}))
        }
        LibraryCommand::Sample { id, offset, count } => Ok(
            json!({"id":id,"offset":offset,"samples":versions::sample(library,&id,offset,count,control)?}),
        ),
        LibraryCommand::Retain { id, reference } => {
            versions::reference(library, &id, &reference, true)?;
            Ok(json!({"id":id,"references":versions::references(library,&id)?}))
        }
        LibraryCommand::Release { id, reference } => {
            versions::reference(library, &id, &reference, false)?;
            Ok(json!({"id":id,"references":versions::references(library,&id)?}))
        }
        LibraryCommand::Delete { id, yes } => {
            ensure!(yes, "Deletion requires --yes");
            versions::delete(library, &id)?;
            Ok(json!({"id":id,"deleted":true}))
        }
    }
}

pub fn run(
    catalog: &Catalog,
    operation: Operation,
    json_output: bool,
    progress: bool,
    quiet: bool,
) -> Result<u8> {
    let control = Control::default();
    control.watch_parent();
    let signal = control.cancel.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    let catalog = catalog.clone();
    let worker_control = control.clone();
    let worker = thread::spawn(move || {
        let (library, _lock) = Library::open(&catalog.storage_dir)?;
        execute(&catalog, &library, operation, &worker_control)
    });
    let mut last = Instant::now();
    while !worker.is_finished() {
        thread::sleep(Duration::from_millis(50));
        if last.elapsed() >= Duration::from_millis(500) {
            let p = control
                .progress
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let unit = if p.phase == "Prepare dictionary forms" {
                "forms"
            } else {
                "bytes"
            };
            if progress {
                eprintln!("{}", progress_json(&p, unit));
            } else if !json_output && !quiet {
                eprintln!("{}: {} {unit}", p.phase, p.done);
            }
            last = Instant::now();
        }
    }
    let result = worker
        .join()
        .map_err(|_| anyhow::anyhow!("Library worker panicked"))?;
    if control.cancel.load(Ordering::Relaxed) {
        if json_output {
            println!(
                "{}",
                json!({"schema_version":2,"ok":false,"cancelled":true})
            );
        }
        return Ok(130);
    }
    let mut result = result?;
    result["schema_version"] = json!(2);
    result["ok"] = json!(true);
    // Both forms show complete reviewable details; --json is the stable machine contract.
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(0)
}

fn progress_json(p: &wifi_wordlists::engine::Progress, unit: &str) -> Value {
    let mut value = json!({"schema_version":2,"type":"progress","phase":p.phase,"done":p.done,"total":p.total,"unit":unit});
    if let Some(entries) = p.entries {
        value["entries"] = json!(entries);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_progress_is_optional_and_cleared_between_phases() {
        let control = Control::default();
        control.phase("Prepare dictionary forms", 0, None);
        control.entries(2, 5);
        control.update(19);
        let snapshot = control.progress.lock().unwrap().clone();
        assert!(control.progress.try_lock().is_ok());
        let value = progress_json(&snapshot, "forms");
        assert_eq!(value["entries"], json!({"done":2,"total":5}));
        assert_eq!(value["done"], 19);
        assert_eq!(value["total"], Value::Null);
        control.phase("Finalize preparation", 0, None);
        let snapshot = control.progress.lock().unwrap().clone();
        assert!(progress_json(&snapshot, "bytes").get("entries").is_none());
    }

    #[test]
    fn cancelled_export_copy_preserves_existing_destination_and_removes_staging() {
        struct CancelAfterRead<'a> {
            input: std::io::Cursor<Vec<u8>>,
            control: &'a Control,
        }
        impl Read for CancelAfterRead<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let count = self.input.read(buffer)?;
                self.control.cancel.store(true, Ordering::Relaxed);
                Ok(count)
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("output.txt");
        fs::write(&output, "keep this").unwrap();
        let control = Control::default();
        let input = CancelAfterRead {
            input: std::io::Cursor::new(vec![b'x'; 500_000]),
            control: &control,
        };
        assert!(stage_export(input, 500_000, &output, &control).is_err());
        assert_eq!(fs::read_to_string(output).unwrap(), "keep this");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn both_exports_are_staged_before_replacing_either_destination() {
        let temp = tempfile::tempdir().unwrap();
        let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("words.txt"), "new words").unwrap();
        let output = temp.path().join("words.txt");
        let manifest = temp.path().join("manifest.json");
        fs::write(&output, "old words").unwrap();
        fs::write(&manifest, "old manifest").unwrap();
        assert!(
            export_pair(
                &library,
                &source,
                &output,
                &manifest,
                true,
                &Control::default()
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(output).unwrap(), "old words");
        assert_eq!(fs::read_to_string(manifest).unwrap(), "old manifest");
    }

    #[cfg(unix)]
    #[test]
    fn exports_cannot_enter_managed_storage_through_a_parent_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&library.root, &alias).unwrap();
        assert!(
            export_destination(&library, &alias.join("words.txt"), true)
                .unwrap_err()
                .to_string()
                .contains("outside managed library")
        );
    }
}
