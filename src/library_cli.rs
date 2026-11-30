use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};
use wifi_wordlists::{
    catalog::Catalog, dictionary, engine::Control, preparation, storage::Library, versions,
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
    /// Ordered, explicit selection: original,lower,capitalize,upper.
    #[arg(long, value_delimiter = ',', required = true)]
    case: Vec<String>,
    #[arg(long, value_parser=["original","ascii","both"], required=true)]
    transliteration: String,
    /// Optional maximum BASE WORD bytes. No minimum or final-password filter.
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

fn export(source: &Path, destination: &Path, overwrite: bool) -> Result<()> {
    let dest = std::path::absolute(destination)?;
    wifi_wordlists::storage::reject_link(&dest)?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(dest.parent().context("Invalid export path")?)?;
    let mut input = fs::File::open(source)?;
    let mut buffer = [0; 65536];
    loop {
        let size = input.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        temporary.write_all(&buffer[..size])?;
    }
    temporary.as_file().sync_all()?;
    if overwrite {
        temporary.persist(dest).map_err(|e| e.error)?;
    } else {
        temporary.persist_noclobber(dest).map_err(|e| e.error)?;
    }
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
    };
    options.validate()?;
    if let (Some(output), Some(manifest)) = (&args.output, &args.manifest) {
        ensure!(
            std::path::absolute(output)? != std::path::absolute(manifest)?,
            "Output and manifest paths must differ"
        );
        for path in [output, manifest] {
            wifi_wordlists::storage::reject_link(path)?;
            ensure!(
                args.overwrite || !path.exists(),
                "Export already exists; use --overwrite explicitly"
            );
        }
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
        (
            args.file.context("Missing preparation input")?,
            args.affix,
            json!({"license":args.license.context("Custom input requires --license")?}),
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
        export(&dir.join("words.txt"), &output, args.overwrite)?;
        export(&dir.join("manifest.json"), &manifest_path, args.overwrite)?;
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
            json!({"id":id,"offset":offset,"samples":versions::sample(library,&id,offset,count)?}),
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
            let p = control.progress.lock().unwrap_or_else(|e| e.into_inner());
            let unit = if p.phase == "Prepare dictionary forms" {
                "forms"
            } else {
                "bytes"
            };
            if progress {
                eprintln!(
                    "{}",
                    json!({"schema_version":2,"type":"progress","phase":p.phase,"done":p.done,"total":p.total,"unit":unit})
                );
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
