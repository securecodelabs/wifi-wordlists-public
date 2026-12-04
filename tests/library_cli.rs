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
fn leet_cli_and_custom_mappings_share_identity_and_reject_mixing() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("words.txt");
    let storage = temp.path().join("library");
    fs::write(&source, "pomidoras\n").unwrap();
    let base = [
        "prepare",
        "--file",
        source.to_str().unwrap(),
        "--license",
        "Synthetic",
        "--case",
        "original",
        "--transliteration",
        "ascii",
        "--json",
    ];
    let mut args = base.to_vec();
    args.extend(["--leet", "--preview"]);
    let preview = success(run(&storage, &args));
    assert!(!storage.join("versions").exists());
    assert_eq!(
        preview["statistics"]["samples"],
        serde_json::json!(["pomidoras", "p0m1d0r45"])
    );
    args.pop();
    let preset = success(run(&storage, &args));
    let mut custom = base.to_vec();
    for mapping in wifi_wordlists::substitutions::LEET {
        custom.extend(["--substitute", mapping]);
    }
    assert_eq!(
        success(run(&storage, &custom))["manifest"]["id"],
        preset["manifest"]["id"]
    );
    args.extend(["--substitute", "o=0"]);
    assert_eq!(run(&storage, &args).status.code(), Some(2));
    for invalid in ["o=00", "ą=a", "o=o"] {
        let mut args = base.to_vec();
        args.extend(["--substitute", invalid]);
        assert!(!run(&storage, &args).status.success());
    }
}

#[cfg(unix)]
#[test]
fn fifo_inputs_manifests_and_catalogs_fail_promptly_instead_of_blocking() {
    use std::{
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    let fifo = temp.path().join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let source = temp.path().join("input.txt");
    fs::write(&source, b"word\n").unwrap();
    let source = source.to_str().unwrap();
    let pipe = fifo.to_str().unwrap();
    let imported = success(run(
        &storage,
        &[
            "library",
            "import",
            "--file",
            source,
            "--license",
            "Synthetic",
            "--json",
        ],
    ));
    let id = imported["manifest"]["id"].as_str().unwrap();
    let manifest = storage.join("versions").join(id).join("manifest.json");
    fs::remove_file(&manifest).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&manifest)
            .status()
            .unwrap()
            .success()
    );
    for args in [
        vec![
            "library",
            "import",
            "--file",
            pipe,
            "--license",
            "Synthetic",
        ],
        vec!["import", "--id", "probable-wpa-top204k", "--file", pipe],
        vec![
            "prepare",
            "--file",
            pipe,
            "--license",
            "Synthetic",
            "--case",
            "original",
            "--transliteration",
            "original",
        ],
        vec![
            "prepare",
            "--file",
            source,
            "--affix",
            pipe,
            "--license",
            "Synthetic",
            "--case",
            "original",
            "--transliteration",
            "original",
        ],
        vec!["library", "info", "--id", id],
        vec!["check"],
    ] {
        let config = if args[0] == "check" {
            pipe
        } else {
            concat!(env!("CARGO_MANIFEST_DIR"), "/catalog.toml")
        };
        let mut child = Command::new(env!("CARGO_BIN_EXE_wifi-wordlists"))
            .args(["--config", config, "--storage-dir"])
            .arg(&storage)
            .args(&args)
            .arg("--json")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("FIFO blocked operation: {args:?}");
            }
            thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let error = report["error"]
            .as_str()
            .or_else(|| report["results"][0]["message"].as_str());
        assert!(
            error.is_some_and(|message| message.contains("regular file")),
            "{report}"
        );
    }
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
fn custom_preparation_rejects_blank_license_before_reading_input() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    for license in ["", " \t\n"] {
        let output = run(
            &storage,
            &[
                "prepare",
                "--file",
                "missing-source.txt",
                "--license",
                license,
                "--case",
                "original",
                "--transliteration",
                "original",
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(1));
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["error"], "License must not be empty");
        assert!(!storage.join("versions").exists());
        assert_eq!(fs::read_dir(&storage).unwrap().count(), 1); // Only the lock file.
    }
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

#[test]
fn exports_cannot_modify_referenced_managed_content_or_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    let source = temp.path().join("source.txt");
    fs::write(&source, "password8\n").unwrap();
    let imported = success(run(
        &storage,
        &[
            "library",
            "import",
            "--file",
            source.to_str().unwrap(),
            "--license",
            "Synthetic",
            "--json",
        ],
    ));
    let id = imported["manifest"]["id"].as_str().unwrap();
    success(run(
        &storage,
        &[
            "library",
            "retain",
            "--id",
            id,
            "--reference",
            "active-job",
            "--json",
        ],
    ));
    let managed = storage.join("versions").join(id);
    fs::write(&source, "replacement8\n").unwrap();
    for (output, manifest) in [
        (managed.join("words.txt"), temp.path().join("export.json")),
        (
            temp.path().join("export.txt"),
            managed.join("manifest.json"),
        ),
        (
            storage.join("new-output.txt"),
            temp.path().join("export.json"),
        ),
    ] {
        let result = run(
            &storage,
            &[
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
                "--overwrite",
                "--json",
            ],
        );
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("outside managed library"));
    }
    success(run(&storage, &["library", "verify", "--id", id, "--json"]));
    assert_eq!(fs::read(managed.join("words.txt")).unwrap(), b"password8\n");
}

#[test]
fn export_paths_cannot_alias_through_parent_traversal() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    let source = temp.path().join("source.txt");
    let output = temp.path().join("output.txt");
    fs::create_dir(temp.path().join("sub")).unwrap();
    let alias = temp.path().join("sub").join("..").join("output.txt");
    fs::write(&source, "password8\n").unwrap();
    fs::write(&output, "keep this").unwrap();
    let result = run(
        &storage,
        &[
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
            alias.to_str().unwrap(),
            "--overwrite",
            "--json",
        ],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("paths must differ"));
    assert_eq!(fs::read_to_string(output).unwrap(), "keep this");
}

#[cfg(windows)]
#[test]
fn export_paths_cannot_alias_through_filename_case_even_before_creation() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path().join("library");
    let source = temp.path().join("source.txt");
    fs::write(&source, "password8\n").unwrap();
    let output = temp.path().join("output.txt");
    let alias = temp.path().join("OUTPUT.TXT");
    for exists in [false, true] {
        if exists {
            fs::write(&output, "keep this").unwrap();
        }
        let result = run(
            &storage,
            &[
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
                alias.to_str().unwrap(),
                "--overwrite",
                "--json",
            ],
        );
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("paths must differ"));
        if exists {
            assert_eq!(fs::read_to_string(&output).unwrap(), "keep this");
        } else {
            assert!(!output.exists());
        }
    }
}
