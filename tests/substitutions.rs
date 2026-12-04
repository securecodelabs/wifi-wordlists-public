use serde_json::{Value, json};
use std::fs;
use wifi_wordlists::{
    engine::Control,
    preparation::{self, Options},
    storage::Library,
    substitutions, versions,
};

fn options(mappings: &[&str]) -> Options {
    Options {
        case: vec!["original".into()],
        transliteration: "ascii".into(),
        max_word_bytes: None,
        max_output_bytes: 1024 * 1024,
        substitutions: mappings.iter().map(|value| (*value).into()).collect(),
    }
}

fn prepared(text: &str, options: &Options) -> (String, Value, String) {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("input.txt");
    fs::write(&source, text).unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let control = Control::default();
    let result = preparation::prepare(
        &library,
        &source,
        None,
        options,
        json!({"license":"test"}),
        &control,
    )
    .unwrap();
    let words = result.temporary.path().join("words.txt");
    let manifest = versions::register(
        &library,
        &words,
        "text",
        result.provenance.clone(),
        options.max_output_bytes,
        &control,
    )
    .unwrap();
    (
        fs::read_to_string(words).unwrap(),
        result.provenance,
        manifest.id,
    )
}

#[test]
fn leet_and_explicit_mappings_preserve_originals_and_have_one_identity() {
    let mut preset = options(&[]);
    preset.transliteration = "both".into();
    preset.substitutions = substitutions::resolve(true, &[]).unwrap();
    let input = "pomidoras\nPOMIDORAS\nŽąsis\npomidoras\n";
    let result = prepared(input, &preset);
    assert_eq!(
        result.0,
        "pomidoras\np0m1d0r45\nPOMIDORAS\nP0M1D0R45\nŽąsis\nŽą515\nZasis\nZ4515\n"
    );
    assert_eq!(
        result.1["options"]["substitutions"],
        json!([
            "A=4", "E=3", "I=1", "O=0", "S=5", "T=7", "a=4", "e=3", "i=1", "o=0", "s=5", "t=7"
        ])
    );
    preset.substitutions.reverse();
    assert_eq!(prepared(input, &preset), result);
}

#[test]
fn replacements_are_simultaneous_case_sensitive_and_keep_literal_targets() {
    assert_eq!(
        prepared("oOo\nab\nab\n", &options(&["o=0", "a=b", "b=8"])).0,
        "oOo\n0O0\nab\nb8\n"
    );
    assert_eq!(
        prepared("sas\nxyz\n", &options(&["s=$", "a= "])).0,
        "sas\n$ $\nxyz\n"
    );
    assert_eq!(prepared("a\n", &options(&["a=="])).0, "a\n=\n");
    assert_eq!(
        prepared("pomidoras\np0mid0r4s\n", &options(&["o=0", "a=4"])).0,
        "pomidoras\np0mid0r4s\n"
    );
}

#[test]
fn no_substitutions_preserve_the_released_v081_wordlist_id() {
    let (words, provenance, id) = prepared("pomidoras\n", &options(&[]));
    assert_eq!(words, "pomidoras\n");
    assert!(provenance["options"].get("substitutions").is_none());
    // Recorded using the unmodified 0.8.1 release, before this implementation.
    assert_eq!(
        id,
        "6166d621f776c42d7f628f8540d8db7ba02fb730709f4d30cb23535cc56b0a6b"
    );
    assert_ne!(prepared("pomidoras\n", &options(&["x=9"])).2, id);
}

#[test]
fn mapping_validation_rejects_ambiguous_or_unbounded_inputs() {
    for bad in [
        "", "o", "o=", "oo=0", "o=00", "1=o", "ą=a", "o=ą", "o=o", "o=\n", "o=\0", "o=\t",
        "o=\u{7f}", " o=0",
    ] {
        assert!(
            substitutions::resolve(false, &[bad.into()]).is_err(),
            "{bad:?}"
        );
    }
    for values in [
        vec!["o=0".into(), "o=0".into()],
        vec!["o=0".into(), "o=9".into()],
        vec!["a=4".into(); 53],
    ] {
        assert!(substitutions::resolve(false, &values).is_err());
    }
    assert!(substitutions::resolve(true, &["a=4".into()]).is_err());
    assert_eq!(
        substitutions::resolve(false, &["o=0".into(), "O=0".into()]).unwrap(),
        vec!["O=0", "o=0"]
    );
}

#[test]
fn substituted_output_limits_and_cancellation_leave_no_published_files() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("input.txt");
    fs::write(&source, "pomidoras\n").unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let mut limited = options(&["o=0"]);
    limited.max_output_bytes = 10; // The original fits; its variant does not.
    let control = Control::default();
    let error =
        preparation::prepare(&library, &source, None, &limited, json!({}), &control).unwrap_err();
    assert!(error.to_string().contains("size limit"));
    control
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        preparation::prepare(
            &library,
            &source,
            None,
            &options(&["o=0"]),
            json!({}),
            &control
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&library.root).unwrap().count(), 1); // Only the lock.
    let mut short = options(&["o=0"]);
    short.max_word_bytes = Some(1);
    assert_eq!(prepared("o\npomidoras\n", &short).0, "o\n0\n");
}
