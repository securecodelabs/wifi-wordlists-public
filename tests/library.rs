use serde_json::json;
use std::{fs, io::Write, sync::atomic::Ordering};
use wifi_wordlists::{
    engine::Control,
    preparation::{self, Options},
    storage::Library,
    versions,
};

fn options() -> Options {
    Options {
        case: vec!["original".into(), "capitalize".into(), "upper".into()],
        transliteration: "both".into(),
        max_word_bytes: None,
        max_output_bytes: 1024 * 1024,
        substitutions: Vec::new(),
    }
}

#[test]
fn preparation_preserves_short_words_maps_lithuanian_and_deduplicates_in_order() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("words.txt");
    fs::write(&source, "ąžuolas\nąžuolas\nū\nž\ne\u{307}\nß\n").unwrap();
    let result = preparation::prepare(
        &library,
        &source,
        None,
        &options(),
        json!({"license":"test"}),
        &Control::default(),
    )
    .unwrap();
    let text = fs::read_to_string(result.temporary.path().join("words.txt")).unwrap();
    assert!(text.starts_with("ąžuolas\nazuolas\nĄžuolas\nAzuolas\nĄŽUOLAS\nAZUOLAS\n"));
    assert!(text.contains("ū\nu\nŪ\nU\n"));
    assert!(text.contains("ė\ne\nĖ\nE\n"));
    assert_eq!(text.matches("ąžuolas\n").count(), 1);
    assert!(text.contains("ß\n") && text.contains("SS\n"));
    assert!(result.statistics.unmapped_ascii > 0);
    assert!(result.statistics.duplicates > 0);
    let again = preparation::prepare(
        &library,
        &source,
        None,
        &options(),
        json!({"license":"test"}),
        &Control::default(),
    )
    .unwrap();
    assert_eq!(
        fs::read(result.temporary.path().join("words.txt")).unwrap(),
        fs::read(again.temporary.path().join("words.txt")).unwrap()
    );
    assert_eq!(result.provenance, again.provenance);
}

#[test]
fn affix_expansion_and_unsupported_rules_are_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("test.dic");
    let aff = temp.path().join("test.aff");
    fs::write(&source, "2\nnamas/AB\nžodis\n").unwrap();
    fs::write(
        &aff,
        "SET UTF-8\nREP 1\nREP a ą # suggestion only\nMAP 1\nMAP aą # suggestion only\nPFX A Y 1\nPFX A 0 ne .\nSFX B Y 1\nSFX B as ai as\n",
    )
    .unwrap();
    let opts = Options {
        case: vec!["original".into()],
        transliteration: "original".into(),
        ..options()
    };
    let control = Control::default();
    let prepared =
        preparation::prepare(&library, &source, Some(&aff), &opts, json!({}), &control).unwrap();
    let text = fs::read_to_string(prepared.temporary.path().join("words.txt")).unwrap();
    assert_eq!(text, "namai\nnamas\nnenamai\nnenamas\nžodis\n");
    let phases = control.completed_phases.lock().unwrap();
    let generation = phases
        .iter()
        .find(|p| p.phase == "Prepare dictionary forms")
        .unwrap();
    assert_eq!(generation.done, 5);
    assert_eq!(generation.entries.unwrap().done, 2);
    assert_eq!(generation.entries.unwrap().total, 2);
    assert!(control.progress.lock().unwrap().entries.is_none());
    drop(phases);
    fs::write(&aff, "SET UTF-8\nCOMPOUNDFLAG X\n").unwrap();
    assert!(
        preparation::prepare(
            &library,
            &source,
            Some(&aff),
            &opts,
            json!({}),
            &Control::default()
        )
        .unwrap_err()
        .to_string()
        .contains("Unsupported affix directive")
    );
}

#[test]
fn registration_is_idempotent_indexed_and_reference_protected() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("many.txt");
    let mut file = fs::File::create(&source).unwrap();
    for i in 0..10001 {
        writeln!(file, "word{i:05}").unwrap();
    }
    drop(file);
    let control = Control::default();
    let manifest = versions::register(
        &library,
        &source,
        "text",
        json!({"source":"synthetic"}),
        200000,
        &control,
    )
    .unwrap();
    assert_eq!(manifest.lines, 10001);
    assert_eq!(manifest.histogram[9], 10001);
    assert_eq!(
        versions::register(
            &library,
            &source,
            "text",
            json!({"source":"synthetic"}),
            200000,
            &control
        )
        .unwrap()
        .id,
        manifest.id
    );
    assert_eq!(versions::list(&library).unwrap().len(), 1);
    for offset in [0, 4095, 4096, 4097, 8192, 10000] {
        assert_eq!(
            versions::sample(&library, &manifest.id, offset, 1, &control).unwrap()[0]["text"],
            format!("word{offset:05}")
        );
    }
    control.cancel.store(true, Ordering::Relaxed);
    assert!(versions::sample(&library, &manifest.id, 0, 1, &control).is_err());
    control.cancel.store(false, Ordering::Relaxed);
    versions::reference(&library, &manifest.id, "job-one", true).unwrap();
    versions::reference(&library, &manifest.id, "job-two", true).unwrap();
    assert!(versions::delete(&library, &manifest.id).is_err());
    versions::reference(&library, &manifest.id, "job-one", false).unwrap();
    assert!(versions::delete(&library, &manifest.id).is_err());
    versions::reference(&library, &manifest.id, "job-two", false).unwrap();
    versions::delete(&library, &manifest.id).unwrap();
    assert!(source.exists());
}

#[test]
fn dictionary_header_errors_and_empty_totals_do_not_become_completed_entries() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("test.dic");
    let affix = temp.path().join("test.aff");
    fs::write(&affix, "SET UTF-8\n").unwrap();
    for text in ["", "not-a-count\n", "2\none\n", "0\none\n"] {
        fs::write(&source, text).unwrap();
        assert!(
            preparation::prepare(
                &library,
                &source,
                Some(&affix),
                &options(),
                json!({}),
                &Control::default()
            )
            .is_err()
        );
    }
    fs::write(&source, "0\n").unwrap();
    let control = Control::default();
    let prepared = preparation::prepare(
        &library,
        &source,
        Some(&affix),
        &options(),
        json!({}),
        &control,
    )
    .unwrap();
    assert_eq!(prepared.statistics.words, 0);
    let phases = control.completed_phases.lock().unwrap();
    let entries = phases
        .iter()
        .find(|p| p.phase == "Prepare dictionary forms")
        .unwrap()
        .entries
        .unwrap();
    assert_eq!((entries.done, entries.total), (0, 0));
}

#[test]
fn failed_or_cancelled_imports_never_publish_and_content_changes_fail_verification() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("words.txt");
    fs::write(&source, b"eight888\n").unwrap();
    let control = Control::default();
    assert!(versions::register(&library, &source, "text", json!({}), 2, &control).is_err());
    control.cancel.store(true, Ordering::Relaxed);
    assert!(versions::register(&library, &source, "text", json!({}), 100, &control).is_err());
    assert!(versions::list(&library).unwrap().is_empty());
    control.cancel.store(false, Ordering::Relaxed);
    let manifest = versions::register(&library, &source, "text", json!({}), 100, &control).unwrap();
    fs::write(
        versions::directory(&library, &manifest.id)
            .unwrap()
            .join("words.txt"),
        b"changed8\n",
    )
    .unwrap();
    assert!(versions::verify(&library, &manifest.id, &control).is_err());
    assert!(versions::directory(&library, "../escape").is_err());
}

#[test]
fn hex_counts_and_preparation_limits_use_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("words.txt");
    fs::write(&source, b"414243\r\n\n00ff\n").unwrap();
    let manifest = versions::register(
        &library,
        &source,
        "hex",
        json!({}),
        100,
        &Control::default(),
    )
    .unwrap();
    assert_eq!(manifest.histogram[3], 1);
    assert_eq!(manifest.histogram[0], 1);
    assert_eq!(manifest.histogram[2], 1);
    fs::write(&source, "ū\nu\n").unwrap();
    let opts = Options {
        case: vec!["original".into()],
        transliteration: "original".into(),
        max_word_bytes: Some(1),
        ..options()
    };
    let prepared = preparation::prepare(
        &library,
        &source,
        None,
        &opts,
        json!({}),
        &Control::default(),
    )
    .unwrap();
    assert_eq!(
        fs::read(prepared.temporary.path().join("words.txt")).unwrap(),
        b"u\n"
    );
    assert_eq!(prepared.statistics.too_long, 1);
    let opts = Options {
        max_output_bytes: 1,
        ..opts
    };
    assert!(
        preparation::prepare(
            &library,
            &source,
            None,
            &opts,
            json!({}),
            &Control::default()
        )
        .is_err()
    );
}

#[test]
fn zero_affix_means_empty_and_cross_products_keep_all_distinct_forms() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("test.dic");
    let aff = temp.path().join("test.aff");
    fs::write(&source, "1\nnamas/AB\n").unwrap();
    fs::write(&aff,"SET UTF-8\nPFX A Y 1\nPFX A 0 ne .\nSFX B Y 3\nSFX B s 0 s\nSFX B as ai as\nSFX B as ų as\n").unwrap();
    let opts = Options {
        case: vec!["original".into()],
        transliteration: "original".into(),
        ..options()
    };
    let prepared = preparation::prepare(
        &library,
        &source,
        Some(&aff),
        &opts,
        json!({}),
        &Control::default(),
    )
    .unwrap();
    let text = fs::read_to_string(prepared.temporary.path().join("words.txt")).unwrap();
    assert_eq!(
        text,
        "namai\nnama\nnamas\nnamų\nnenamai\nnenama\nnenamas\nnenamų\n"
            .lines()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|w| format!("{w}\n"))
            .collect::<String>()
    );
}

#[test]
fn changed_sparse_index_and_utf16_fail_before_use() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("words.txt");
    fs::write(&source, b"\xef\xbb\xbfpassword\r\n").unwrap();
    let manifest = versions::register(
        &library,
        &source,
        "text",
        json!({}),
        100,
        &Control::default(),
    )
    .unwrap();
    assert_eq!(manifest.histogram[8], 1);
    let dir = versions::directory(&library, &manifest.id).unwrap();
    fs::write(dir.join("index.bin"), 1u64.to_le_bytes()).unwrap();
    assert!(versions::sample(&library, &manifest.id, 0, 1, &Control::default()).is_err());
    fs::write(&source, b"\xff\xfep\0a\0\n\0").unwrap();
    assert!(
        versions::register(
            &library,
            &source,
            "text",
            json!({}),
            100,
            &Control::default()
        )
        .is_err()
    );
}

#[test]
fn paired_dictionary_download_retries_after_primary_was_already_imported() {
    use sha2::{Digest, Sha256};
    use std::{io::Read, net::TcpListener, thread};
    use wifi_wordlists::{
        catalog::{Catalog, DictionarySource, Format},
        engine::{self, Action},
    };
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("test.dic");
    let dic = b"1\nword\n";
    fs::write(&source, dic).unwrap();
    let aff = b"SET UTF-8\n";
    let license = b"Synthetic fixture license\n";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut entry = Catalog::parse(include_str!("../catalog.toml"))
        .unwrap()
        .wordlists
        .remove(0);
    entry.id = "paired-fixture".into();
    entry.filename = "test.dic".into();
    entry.format = Format::Plain;
    entry.url = Some(format!("{base}/primary-must-not-be-downloaded"));
    entry.sha256 = Some(hex::encode_upper(Sha256::digest(dic)));
    entry.md5 = None;
    entry.dictionary = Some(DictionarySource {
        revision: "0".repeat(40),
        aff_url: format!("{base}/aff"),
        aff_sha256: hex::encode_upper(Sha256::digest(aff)),
        license_url: format!("{base}/license"),
        license_sha256: hex::encode_upper(Sha256::digest(license)),
    });
    let control = Control::default();
    engine::run(&library, &entry, &Action::Import(source), &control).unwrap();
    assert!(wifi_wordlists::dictionary::inputs(&library, &entry, &control).is_err());
    let server = thread::spawn(move || {
        for expected in ["/aff", "/license"] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            assert!(String::from_utf8_lossy(&request).starts_with(&format!("GET {expected} ")));
            let body: &[u8] = if expected == "/aff" { aff } else { license };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        }
    });
    engine::run(&library, &entry, &Action::Download, &control).unwrap();
    server.join().unwrap();
    // All three uppercase checksums must work offline on subsequent reuse too.
    engine::run(&library, &entry, &Action::Download, &control).unwrap();
    let (_, aff_path, provenance) =
        wifi_wordlists::dictionary::inputs(&library, &entry, &control).unwrap();
    assert_eq!(provenance["license_text"], "Synthetic fixture license\n");
    fs::write(aff_path, b"changed").unwrap();
    assert!(engine::run(&library, &entry, &Action::Verify, &control).is_err());
    assert!(engine::run(&library, &entry, &Action::Unpack, &control).is_err());
}

#[test]
fn references_reject_case_aliases_without_releasing_the_canonical_reference() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, "password8\n").unwrap();
    let manifest = versions::register(
        &library,
        &source,
        "text",
        json!({}),
        100,
        &Control::default(),
    )
    .unwrap();
    versions::reference(&library, &manifest.id, "job-a", true).unwrap();
    for alias in ["Job-A", "JOB-A", "jób-a", "job.a"] {
        assert!(versions::reference(&library, &manifest.id, alias, true).is_err());
        assert!(versions::reference(&library, &manifest.id, alias, false).is_err());
    }
    assert_eq!(
        versions::references(&library, &manifest.id).unwrap(),
        ["job-a"]
    );
    assert!(versions::delete(&library, &manifest.id).is_err());
    versions::reference(&library, &manifest.id, "job-b", true).unwrap();
    versions::reference(&library, &manifest.id, "job-a", false).unwrap();
    assert_eq!(
        versions::references(&library, &manifest.id).unwrap(),
        ["job-b"]
    );
    assert!(versions::delete(&library, &manifest.id).is_err());
}

#[test]
fn affix_stripping_requires_a_matching_nonempty_remainder() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("source.dic");
    let affix = temp.path().join("source.aff");
    fs::write(&source, "4\nword/AB\na/AB\nax/AB\nxa/AB\n").unwrap();
    fs::write(
        &affix,
        "SET UTF-8\nPFX A Y 1\nPFX A a p .\nSFX B Y 1\nSFX B a s .\n",
    )
    .unwrap();
    let opts = Options {
        case: vec!["original".into()],
        transliteration: "original".into(),
        ..options()
    };
    let result = preparation::prepare(
        &library,
        &source,
        Some(&affix),
        &opts,
        json!({}),
        &Control::default(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(result.temporary.path().join("words.txt")).unwrap(),
        "word\na\nax\npx\nxa\nxs\n"
    );
}

#[test]
fn duplicate_stems_preserve_source_entry_order_and_stable_first_occurrence() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("source.dic");
    let affix = temp.path().join("source.aff");
    fs::write(&source, "3\nstem/A\nother\nstem/B\n").unwrap();
    fs::write(
        &affix,
        "SET UTF-8\nPFX A N 1\nPFX A 0 z .\nPFX B N 1\nPFX B 0 a .\n",
    )
    .unwrap();
    let opts = Options {
        case: vec!["original".into()],
        transliteration: "original".into(),
        ..options()
    };
    let result = preparation::prepare(
        &library,
        &source,
        Some(&affix),
        &opts,
        json!({}),
        &Control::default(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(result.temporary.path().join("words.txt")).unwrap(),
        "stem\nzstem\nother\nastem\n"
    );
    assert_eq!(result.statistics.duplicates, 1);
    assert_eq!(result.provenance["preparation_version"], 3);
    assert_eq!(
        result.provenance["enumeration"],
        "source-entry-then-lexical-form-v2"
    );
}

#[test]
fn preparation_rejects_embedded_carriage_returns_even_when_length_filter_would_skip_them() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let source = temp.path().join("source.txt");
    for text in [b"word\r\r\n".as_slice(), b"wo\rrd\n", b"word\0\n"] {
        fs::write(&source, text).unwrap();
        let opts = Options {
            max_word_bytes: Some(1),
            ..options()
        };
        assert!(
            preparation::prepare(
                &library,
                &source,
                None,
                &opts,
                json!({}),
                &Control::default()
            )
            .unwrap_err()
            .to_string()
            .contains("line separator or NUL")
        );
    }
    fs::write(&source, "word\r\nnext\nlast").unwrap();
    let opts = Options {
        case: vec!["original".into()],
        transliteration: "original".into(),
        ..options()
    };
    let prepared = preparation::prepare(
        &library,
        &source,
        None,
        &opts,
        json!({}),
        &Control::default(),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(prepared.temporary.path().join("words.txt")).unwrap(),
        "word\nnext\nlast\n"
    );
}

fn large_cross_product_fixture(root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let source = root.join("source.dic");
    let affix = root.join("source.aff");
    fs::write(&source, "1\nstem/AB\n").unwrap();
    let mut rules = String::from("SET UTF-8\nPFX A Y 1024\n");
    for i in 0..1024 {
        rules.push_str(&format!("PFX A 0 p{i:04} .\n"));
    }
    rules.push_str("SFX B Y 1024\n");
    for i in 0..1024 {
        rules.push_str(&format!("SFX B 0 s{i:04} .\n"));
    }
    fs::write(&affix, rules).unwrap();
    (source, affix)
}

#[test]
fn cross_product_staging_is_bounded_even_before_a_small_output_limit_is_checked() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let (source, affix) = large_cross_product_fixture(temp.path());
    let opts = Options {
        max_output_bytes: 1,
        ..options()
    };
    let error = preparation::prepare(
        &library,
        &source,
        Some(&affix),
        &opts,
        json!({}),
        &Control::default(),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expansion exceeds staging limits"),
        "{error:#}"
    );
    assert_eq!(fs::read_dir(&library.root).unwrap().count(), 1); // only the library lock
}

#[test]
fn cancellation_interrupts_raw_affix_expansion_and_cleans_both_databases() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let (source, affix) = large_cross_product_fixture(temp.path());
    let control = Control::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            preparation::prepare(
                &library,
                &source,
                Some(&affix),
                &options(),
                json!({}),
                &control,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut expanding = false;
        while !worker.is_finished() && Instant::now() < deadline {
            expanding = fs::read_dir(&library.root).unwrap().any(|entry| {
                // Windows directory metadata may lag an open writer. Query a
                // file handle so this observes SQLite's active staging writes.
                fs::read_dir(entry.unwrap().path())
                    .ok()
                    .is_some_and(|files| {
                        files.filter_map(Result::ok).any(|file| {
                            fs::File::open(file.path())
                                .and_then(|file| file.metadata())
                                .is_ok_and(|meta| meta.is_file() && meta.len() >= 65536)
                        })
                    })
            });
            if expanding {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        control.cancel.store(true, Ordering::Relaxed);
        let error = worker.join().unwrap().unwrap_err();
        assert!(
            expanding,
            "Did not observe raw expansion staging: {error:#}"
        );
        assert!(error.to_string().contains("Cancelled"), "{error:#}");
    });
    assert_eq!(fs::read_dir(&library.root).unwrap().count(), 1);
}
