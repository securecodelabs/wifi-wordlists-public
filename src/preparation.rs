//! Explicit UTF-8 normalization, case variants and Lithuanian transliteration.
use crate::{
    engine::Control,
    storage::{Library, open_regular},
    substitutions::{self, Mapping},
    versions,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::Path,
};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Options {
    pub case: Vec<String>,
    pub transliteration: String,
    pub max_word_bytes: Option<usize>,
    pub max_output_bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub substitutions: Vec<String>,
}

impl Options {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.case.is_empty(), "Select at least one case variant");
        let mut seen = HashSet::new();
        for case in &self.case {
            ensure!(
                matches!(case.as_str(), "original" | "lower" | "capitalize" | "upper")
                    && seen.insert(case),
                "Unknown or duplicate case variant"
            );
        }
        ensure!(
            matches!(self.transliteration.as_str(), "original" | "ascii" | "both"),
            "Unknown transliteration mode"
        );
        ensure!(
            self.max_output_bytes > 0 && self.max_word_bytes != Some(0),
            "Size limits must be positive"
        );
        Ok(())
    }
}

#[derive(Default, Debug, Serialize)]
pub struct Statistics {
    pub expanded_forms: u64,
    pub duplicates: u64,
    pub unmapped_ascii: u64,
    pub too_long: u64,
    pub empty: u64,
    pub words: u64,
    pub bytes: u64,
    pub samples: Vec<String>,
}

#[derive(Debug)]
pub struct Prepared {
    pub temporary: tempfile::TempDir,
    pub statistics: Statistics,
    pub provenance: serde_json::Value,
}

fn ascii(word: &str) -> Option<String> {
    word.chars()
        .map(|c| {
            Some(match c {
                'ą' => 'a',
                'č' => 'c',
                'ę' | 'ė' => 'e',
                'į' => 'i',
                'š' => 's',
                'ų' | 'ū' => 'u',
                'ž' => 'z',
                'Ą' => 'A',
                'Č' => 'C',
                'Ę' | 'Ė' => 'E',
                'Į' => 'I',
                'Š' => 'S',
                'Ų' | 'Ū' => 'U',
                'Ž' => 'Z',
                c if c.is_ascii() => c,
                _ => return None,
            })
        })
        .collect()
}

struct Writer<'a> {
    options: &'a Options,
    control: &'a Control,
    library: &'a Library,
    database: Connection,
    output: BufWriter<File>,
    stats: Statistics,
    substitutions: Option<Mapping>,
}

impl Writer<'_> {
    fn variants(&mut self, word: &str) -> Result<()> {
        self.emit(word)?;
        if let Some(variant) = self
            .substitutions
            .as_ref()
            .and_then(|map| map.variant(word))
        {
            self.control.check()?;
            self.emit(&variant)?;
        }
        Ok(())
    }

    fn emit(&mut self, word: &str) -> Result<()> {
        if word.is_empty() {
            self.stats.empty += 1;
            return Ok(());
        }
        if self.options.max_word_bytes.is_some_and(|n| word.len() > n) {
            self.stats.too_long += 1;
            return Ok(());
        }
        ensure!(
            !word.contains(['\n', '\r', '\0']),
            "Prepared word contains a line separator or NUL"
        );
        let inserted = self
            .database
            .prepare_cached("INSERT OR IGNORE INTO seen(word) VALUES(?1)")?
            .execute([word])?;
        if inserted == 0 {
            self.stats.duplicates += 1;
            return Ok(());
        }
        let bytes = word.len() as u64 + 1;
        ensure!(
            self.stats
                .bytes
                .checked_add(bytes)
                .is_some_and(|n| n <= self.options.max_output_bytes),
            "Preparation output exceeds the size limit"
        );
        self.output.write_all(word.as_bytes())?;
        self.output.write_all(b"\n")?;
        self.stats.words += 1;
        self.stats.bytes += bytes;
        if self.stats.samples.len() < 12 {
            self.stats.samples.push(word.into());
        }
        if self.stats.words.is_multiple_of(4096) {
            self.library.check_space(0)?;
            self.database.execute_batch("COMMIT; BEGIN IMMEDIATE;")?;
        }
        Ok(())
    }

    fn word(&mut self, word: &str) -> Result<()> {
        self.control.check()?;
        self.stats.expanded_forms += 1;
        self.control.update(self.stats.expanded_forms);
        let normalized: String = word.nfc().collect();
        for case in &self.options.case {
            let cased = match case.as_str() {
                "original" => normalized.clone(),
                "lower" => normalized.to_lowercase(),
                "upper" => normalized.to_uppercase(),
                "capitalize" => {
                    let mut chars = normalized.chars();
                    chars
                        .next()
                        .map(|c| {
                            c.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
                        })
                        .unwrap_or_default()
                }
                _ => unreachable!(),
            };
            let cased: String = cased.nfc().collect();
            if self.options.transliteration != "ascii" {
                self.variants(&cased)?;
            }
            if self.options.transliteration != "original" {
                if let Some(value) = ascii(&cased) {
                    self.variants(&value)?;
                } else {
                    self.stats.unmapped_ascii += 1;
                }
            }
        }
        Ok(())
    }
}

fn validate_affix(aff: &str) -> Result<HashSet<char>> {
    let mut flags = HashSet::new();
    let mut utf8 = false;
    for line in aff.lines() {
        let tokens: Vec<_> = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if tokens.is_empty() {
            continue;
        }
        match tokens[0] {
            "SET" => {
                ensure!(
                    tokens.get(1) == Some(&"UTF-8"),
                    "Only declared UTF-8 dictionaries are supported"
                );
                utf8 = true;
            }
            "TRY" | "REP" | "MAP" => (), // Spell-suggestion directives do not generate words.
            "PFX" | "SFX" => {
                ensure!(
                    tokens.len() >= 4 && tokens[1].len() == 1 && tokens[1].is_ascii(),
                    "Unsupported affix flag syntax"
                );
                flags.insert(tokens[1].chars().next().unwrap());
                if tokens.len() >= 5 {
                    ensure!(
                        !tokens[3].contains('/'),
                        "Continuation affixes are unsupported"
                    );
                }
            }
            other => bail!("Unsupported affix directive: {other}"),
        }
    }
    ensure!(utf8, "Missing SET UTF-8 directive");
    Ok(flags)
}

// These are per-entry staging limits, separate from final output limits. Raw
// forms are sorted on disk; no prefix/suffix cross product is held in memory.
const MAX_ENTRY_FORMS: u64 = 1_000_000;
const MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRY_ATTEMPTS: u64 = 5_000_000;

struct Expansion<'a> {
    database: &'a Connection,
    control: &'a Control,
    library: &'a Library,
    forms: u64,
    bytes: u64,
    attempts: u64,
}

impl Expansion<'_> {
    fn add(&mut self, word: &str) -> Result<()> {
        self.control.check()?;
        let inserted = self
            .database
            .prepare_cached("INSERT OR IGNORE INTO forms(word) VALUES(?1)")?
            .execute([word])?;
        if inserted != 0 {
            self.forms += 1;
            self.bytes += word.len() as u64;
            ensure!(
                self.forms <= MAX_ENTRY_FORMS && self.bytes <= MAX_ENTRY_BYTES,
                "Dictionary entry expansion exceeds staging limits (1,000,000 forms / 64 MiB)"
            );
            if self.forms.is_multiple_of(4096) {
                self.library.check_space(0)?;
            }
        }
        Ok(())
    }

    fn apply(
        &mut self,
        rule: &zspell::AfxRule,
        index: usize,
        stem: &str,
    ) -> Result<Option<String>> {
        self.control.check()?;
        self.attempts += 1;
        ensure!(
            self.attempts <= MAX_ENTRY_ATTEMPTS,
            "Dictionary entry exceeds 5,000,000 affix rule evaluations"
        );
        Ok(rule.apply_pattern_at(index, stem))
    }
}

fn expand_entry(
    dictionary: &zspell::Dictionary,
    line: &str,
    expansion: &mut Expansion<'_>,
) -> Result<()> {
    let (stem, flags) = line.split_once('/').unwrap_or((line, ""));
    expansion.add(stem)?;
    let mut seen = HashSet::new();
    let rules = flags
        .bytes()
        .filter(|flag| seen.insert(*flag))
        .map(|flag| {
            dictionary
                .affix_rule(flag)
                .context("Unknown or unsupported dictionary flag")
        })
        .collect::<Result<Vec<_>>>()?;
    for rule in &rules {
        for index in 0..rule.pattern_count() {
            if let Some(word) = expansion.apply(rule, index, stem)? {
                expansion.add(&word)?;
                if rule.is_pfx() && rule.can_combine() {
                    for suffix in rules.iter().filter(|r| !r.is_pfx() && r.can_combine()) {
                        for suffix_index in 0..suffix.pattern_count() {
                            if let Some(combined) = expansion.apply(suffix, suffix_index, &word)? {
                                expansion.add(&combined)?;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn text_line(bytes: &[u8]) -> Result<&str> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let line = std::str::from_utf8(line)?;
    ensure!(
        !line.contains(['\n', '\r', '\0']),
        "Prepared word contains a line separator or NUL"
    );
    Ok(line)
}

fn expand(source: &Path, aff: &str, scratch: &Path, writer: &mut Writer<'_>) -> Result<()> {
    let flags = validate_affix(aff)?;
    // zspell's suggestion-table parser is unsuitable for the pinned LT comments.
    // Validate the full source first, then pass only word-generation directives.
    // REP/MAP/TRY cannot change the accepted affix expansion or emitted forms.
    let generation_affix = aff
        .lines()
        .filter_map(|line| {
            let line = line.split('#').next().unwrap_or("").trim();
            matches!(line.split_whitespace().next(), Some("SET" | "PFX" | "SFX")).then_some(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let dictionary = zspell::builder()
        .config_str(&generation_affix)
        .dict_str("0\n")
        .build()
        .context("Invalid dictionary affix rules")?;
    let mut reader = BufReader::new(open_regular(source)?);
    let mut buffer = Vec::new();
    versions::read_line(&mut reader, &mut buffer)?;
    let expected: u64 = std::str::from_utf8(&buffer)?
        .trim()
        .parse()
        .context("Invalid dictionary entry count")?;
    writer.control.entries(0, expected);
    let forms_file = tempfile::NamedTempFile::new_in(scratch)?;
    let forms = Connection::open(forms_file.path())?;
    forms.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA temp_store=FILE; PRAGMA cache_size=-8192; CREATE TABLE forms(word TEXT PRIMARY KEY) WITHOUT ROWID; BEGIN IMMEDIATE;")?;
    let mut entries = 0;
    while versions::read_line(&mut reader, &mut buffer)? > 0 {
        writer.control.check()?;
        let line = text_line(&buffer)?;
        ensure!(
            !line.is_empty() && !line.chars().any(char::is_whitespace) && !line.contains('\\'),
            "Unsupported dictionary entry syntax"
        );
        if let Some((_, suffix)) = line.split_once('/') {
            ensure!(
                !suffix.contains('/') && suffix.chars().all(|c| flags.contains(&c)),
                "Unknown or unsupported dictionary flag"
            );
        }
        ensure!(!line.starts_with('/'), "Dictionary stem must not be empty");
        writer.library.check_space(0)?;
        forms.execute("DELETE FROM forms", [])?;
        let mut expansion = Expansion {
            database: &forms,
            control: writer.control,
            library: writer.library,
            forms: 0,
            bytes: 0,
            attempts: 0,
        };
        expand_entry(&dictionary, line, &mut expansion)?;
        // BINARY collation matches Rust's lexical UTF-8 ordering. Only one row is
        // retained at a time; repeated stems keep their separate entry positions.
        let mut ordered =
            forms.prepare_cached("SELECT word FROM forms ORDER BY word COLLATE BINARY")?;
        for row in ordered.query_map([], |row| row.get::<_, String>(0))? {
            writer.word(&row?)?;
        }
        entries += 1;
        writer.control.entries(entries, expected);
    }
    forms.execute_batch("COMMIT;")?;
    ensure!(
        entries == expected,
        "Dictionary count mismatch: declared {expected}, read {entries}"
    );
    Ok(())
}

pub fn prepare(
    library: &Library,
    source: &Path,
    affix: Option<&Path>,
    options: &Options,
    provenance: serde_json::Value,
    control: &Control,
) -> Result<Prepared> {
    options.validate()?;
    let mut options = options.clone();
    options.substitutions = substitutions::resolve(false, &options.substitutions)?;
    crate::storage::reject_link(source)?;
    library.check_space(0)?;
    let source_hash = versions::file_hash(source, control)?;
    let temporary = tempfile::Builder::new()
        .prefix(".prepare-")
        .tempdir_in(&library.root)?;
    let database = Connection::open(temporary.path().join("deduplicate.sqlite"))?;
    database.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA temp_store=FILE; PRAGMA cache_size=-8192; CREATE TABLE seen(word TEXT PRIMARY KEY) WITHOUT ROWID; BEGIN IMMEDIATE;")?;
    let mut writer = Writer {
        options: &options,
        control,
        library,
        database,
        output: BufWriter::new(File::create(temporary.path().join("words.txt"))?),
        stats: Statistics::default(),
        substitutions: (!options.substitutions.is_empty())
            .then(|| Mapping::new(&options.substitutions)),
    };
    control.phase("Prepare dictionary forms", 0, None);
    let affix_hash = if let Some(affix) = affix {
        crate::storage::reject_link(affix)?;
        ensure!(
            fs::metadata(affix)?.len() <= 2 * 1024 * 1024,
            "Affix file exceeds 2 MiB"
        );
        let hash = versions::file_hash(affix, control)?;
        expand(
            source,
            &fs::read_to_string(affix)?,
            temporary.path(),
            &mut writer,
        )?;
        Some(hash)
    } else {
        let mut reader = BufReader::new(open_regular(source)?);
        let mut buffer = Vec::new();
        let mut first = true;
        while versions::read_line(&mut reader, &mut buffer)? > 0 {
            let mut line = text_line(&buffer)?;
            if first {
                line = line.strip_prefix('\u{feff}').unwrap_or(line);
                first = false;
            }
            writer.word(line)?;
        }
        None
    };
    control.check()?;
    control.phase("Finalize preparation", 0, None);
    ensure!(
        versions::file_hash(source, control)? == source_hash,
        "Preparation source changed"
    );
    if let Some(affix) = affix {
        ensure!(
            Some(versions::file_hash(affix, control)?) == affix_hash,
            "Affix source changed"
        );
    }
    writer.database.execute_batch("COMMIT;")?;
    writer.output.flush()?;
    writer.output.get_ref().sync_all()?;
    let stats = writer.stats;
    drop(writer.output);
    drop(writer.database);
    let provenance = serde_json::json!({"preparation_version":3,"enumeration":"source-entry-then-lexical-form-v2","expander":"zspell-0.5.5+wifi2","source_sha256":source_hash,"affix_sha256":affix_hash,"options":options,"source":provenance});
    Ok(Prepared {
        temporary,
        statistics: stats,
        provenance,
    })
}
