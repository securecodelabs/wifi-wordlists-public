use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(storage: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wifi-wordlists"))
        .args([
            "--config",
            concat!(env!("CARGO_MANIFEST_DIR"), "/catalog.toml"),
            "--storage-dir",
        ])
        .arg(storage)
        .args(args)
        .output()
        .unwrap()
}
fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["schema_version"], 2);
    assert_eq!(value["ok"], true);
    value
}

#[test]
fn preview_does_not_publish_and_registered_version_is_reusable() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    let source = temp.path().join("words.txt");
    fs::write(&source, "žodis\nžodis\na\n").unwrap();
    let mut args = vec![
        "prepare",
        "--file",
        source.to_str().unwrap(),
        "--license",
        "Synthetic",
        "--case",
        "original,upper",
        "--transliteration",
        "both",
        "--json",
    ];
    args.push("--preview");
    let preview = success(run(&storage, &args));
    assert_eq!(preview["preview"], true);
    assert!(!storage.join("versions").exists());
    args.pop();
    let prepared = success(run(&storage, &args));
    let id = prepared["manifest"]["id"].as_str().unwrap();
    let again = success(run(&storage, &args));
    assert_eq!(again["manifest"]["id"], id);
    let listed = success(run(&storage, &["library", "list", "--json"]));
    assert_eq!(listed["versions"].as_array().unwrap().len(), 1);
    success(run(
        &storage,
        &[
            "library",
            "retain",
            "--id",
            id,
            "--reference",
            "job-example",
            "--json",
        ],
    ));
    assert_eq!(
        run(&storage, &["library", "delete", "--id", id, "--yes"])
            .status
            .code(),
        Some(1)
    );
    success(run(
        &storage,
        &[
            "library",
            "release",
            "--id",
            id,
            "--reference",
            "job-example",
            "--json",
        ],
    ));
    success(run(
        &storage,
        &["library", "delete", "--id", id, "--yes", "--json"],
    ));
}

#[test]
fn old_aliases_and_positional_selectors_are_rejected_without_storage() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    for args in [
        vec!["--list"],
        vec!["info", "rockyou-original"],
        vec!["download", "--id", "rockyou-original", "--unpack"],
        vec!["list", "--no-progress"],
        vec!["delete", "rockyou-original", "all", "--yes"],
    ] {
        assert_eq!(run(&storage, &args).status.code(), Some(2), "{args:?}");
        assert!(!storage.exists());
    }
}

#[test]
fn explicit_preparation_options_and_export_replacement_are_enforced() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    let source = temp.path().join("words.txt");
    fs::write(&source, "a\n").unwrap();
    assert_eq!(
        run(
            &storage,
            &[
                "prepare",
                "--file",
                source.to_str().unwrap(),
                "--case",
                "original",
                "--transliteration",
                "original"
            ]
        )
        .status
        .code(),
        Some(2)
    );
    let output = temp.path().join("output.txt");
    let manifest = temp.path().join("manifest.json");
    fs::write(&output, "existing").unwrap();
    let mut args = vec![
        "prepare",
        "--file",
        source.to_str().unwrap(),
        "--license",
        "Synthetic",
        "--case",
        "original",
        "--transliteration",
        "original",
        "--output",
        output.to_str().unwrap(),
        "--manifest",
        manifest.to_str().unwrap(),
        "--json",
    ];
    assert_eq!(run(&storage, &args).status.code(), Some(1));
    assert_eq!(fs::read_to_string(&output).unwrap(), "existing");
    args.push("--overwrite");
    success(run(&storage, &args));
    assert_eq!(fs::read_to_string(output).unwrap(), "a\n");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(manifest).unwrap()).unwrap()["schema_version"],
        2
    );
}
