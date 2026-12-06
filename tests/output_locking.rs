#[path = "../src/output_lock.rs"]
mod output_lock;
#[path = "support/output_owner.rs"]
mod owner;

use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

#[test]
fn lock_owner_process() {
    owner::hold_in_child();
}

#[test]
fn separate_libraries_cannot_mix_exports_and_retry_after_owner_death() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.txt");
    let words = root.path().join("words.txt");
    let manifest = root.path().join("manifest.json");
    fs::write(&source, "review-password\n").unwrap();
    fs::write(&words, b"old words").unwrap();
    fs::write(&manifest, b"old manifest").unwrap();
    let owner = owner::Owner::start(root.path());
    let run = |library: &str, output: &Path, metadata: &Path| {
        Command::new(env!("CARGO_BIN_EXE_wifi-wordlists"))
            .arg("--config")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/catalog.toml"))
            .arg("--storage-dir")
            .arg(root.path().join(library))
            .args(["--json", "prepare", "--file"])
            .arg(&source)
            .args([
                "--license",
                "Synthetic",
                "--case",
                "original",
                "--transliteration",
                "original",
            ])
            .arg("--output")
            .arg(output)
            .arg("--manifest")
            .arg(metadata)
            .arg("--overwrite")
            .output()
            .unwrap()
    };
    let other_words = root.path().join("aaa.txt");
    let other_manifest = root.path().join("other.json");
    fs::create_dir(root.path().join("nested")).unwrap();
    let alias = root.path().join("nested/../words.txt");
    for (index, (output, metadata)) in [
        (&words, &manifest),
        (&words, &other_manifest),
        (&other_words, &manifest),
        (&manifest, &words),
        (&alias, &other_manifest),
    ]
    .into_iter()
    .enumerate()
    {
        let result = run(&format!("library-{index}"), output, metadata);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("Output is busy"),
            "{result:?}"
        );
        assert_eq!(fs::read(&words).unwrap(), b"old words");
        assert_eq!(fs::read(&manifest).unwrap(), b"old manifest");
        assert!(!other_words.exists() && !other_manifest.exists());
    }
    #[cfg(windows)]
    {
        let result = run(
            "case-alias",
            &root.path().join("WORDS.TXT"),
            &other_manifest,
        );
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("Output is busy"));
        assert!(!other_manifest.exists());
    }
    let independent = run("independent-library", &other_words, &other_manifest);
    assert!(independent.status.success(), "{independent:?}");
    assert_eq!(fs::read(&words).unwrap(), b"old words");
    assert_eq!(fs::read(&manifest).unwrap(), b"old manifest");
    drop(owner);
    let result = run("retry-library", &words, &manifest);
    assert!(result.status.success(), "{result:?}");
    let bytes = fs::read(words).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    assert_eq!(document["sha256"], format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(bytes, b"review-password\n");
}

#[test]
fn failed_partial_acquisition_releases_earlier_locks() {
    owner::partial_failure_releases_ownership();
}

#[test]
fn outputs_cannot_replace_their_lock_namespace() {
    owner::reserved_namespace_cannot_be_an_output();
}
