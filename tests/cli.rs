use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use wifi_wordlists::catalog::Catalog;

fn cli(config: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wifi-wordlists"))
        .arg("--config")
        .arg(config)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn config_relative_storage_and_confirmed_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("catalog with spaces.toml");
    let mut catalog = Catalog::parse(include_str!("../catalog.toml")).unwrap();
    catalog.wordlists.truncate(1);
    catalog.storage_dir = "my local library".into();
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    let root = temp.path().join("my local library");
    assert!(cli(&config, &["check"]).status.success());
    assert!(!root.exists());
    let source = temp.path().join("my words.txt");
    fs::write(&source, b"synthetic-password\n").unwrap();
    let id = &catalog.wordlists[0].id;
    let output = cli(
        &config,
        &["import", "--id", id, "--file", source.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(cli(&config, &["unpack", "--id", id]).status.success());
    let ready = root
        .join(id)
        .join("ready")
        .join(&catalog.wordlists[0].filename);
    assert_eq!(fs::read(&ready).unwrap(), fs::read(&source).unwrap());
    assert!(
        !cli(&config, &["delete", "--id", id, "--kind", "all"])
            .status
            .success()
    );
    assert!(ready.exists());
    assert!(
        cli(&config, &["delete", "--id", id, "--kind", "all", "--yes"])
            .status
            .success()
    );
    assert!(!root.join(id).exists());
    assert!(source.exists());
}

#[test]
fn unknown_read_action_ids_do_not_create_storage() {
    for action in ["info", "paths", "open", "wifi-gpu"] {
        let (temp, config, _) = fixture();
        let output = cli(&config, &[action, "--id", "unknown-entry", "--json"]);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(json_output(&output)["ok"], false);
        assert!(!temp.path().join("library").exists(), "{action}");
    }
}

#[test]
fn invalid_menu_and_preview_options_do_not_create_storage() {
    for args in [
        vec!["tui", "--json"],
        vec!["tui", "--quiet"],
        vec!["preview", "--json"],
        vec!["preview", "--width", "39"],
        vec!["preview", "--height", "101"],
    ] {
        let (temp, config, _) = fixture();
        let output = cli(&config, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(!temp.path().join("library").exists(), "{args:?}");
    }
}

#[test]
fn noninteractive_menu_attempts_do_not_create_storage() {
    for args in [vec![], vec!["tui"]] {
        let (temp, config, _) = fixture();
        let output = cli(&config, &args);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("needs a terminal"));
        assert!(!temp.path().join("library").exists(), "{args:?}");
    }
}

#[test]
fn list_error_identifies_the_entry_with_an_invalid_receipt() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "second", false);
    fs::write(temp.path().join("library/second/receipt.json"), b"{broken").unwrap();
    let output = cli(&config, &["list", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let report = json_output(&output);
    assert_eq!(report["ok"], false);
    let error = report["error"].as_str().unwrap();
    assert!(error.contains("second"), "{error}");
    assert!(error.contains("Invalid saved receipt"), "{error}");
}

#[test]
fn preview_and_unknown_id_report_correct_status() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("catalog.toml");
    fs::write(&config, include_str!("../catalog.toml")).unwrap();
    let output = cli(&config, &["preview", "--width", "120", "--height", "40"]);
    assert!(output.status.success());
    let screen = String::from_utf8_lossy(&output.stdout);
    assert!(screen.contains("WiFi Wordlists"));
    assert!(screen.contains("RockYou2024"));
    assert!(screen.contains("Q Quit"));
    assert!(
        !cli(&config, &["verify", "--id", "does-not-exist"])
            .status
            .success()
    );
}

#[test]
fn gpu_guide_cli_uses_actual_nested_files_and_explicit_executable_and_capture() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "first", true);
    let ready = temp.path().join("library/first/ready");
    fs::create_dir(ready.join("nested")).unwrap();
    let words = ready.join("nested/O'Brien $words.txt");
    fs::write(&words, b"other-password\n").unwrap();
    let executable = temp.path().join("wifi gpu.exe");
    fs::write(&executable, b"not executable; must never be launched").unwrap();
    let hashes = temp.path().join("capture file.hc22000");
    let output = cli(
        &config,
        &[
            "wifi-gpu",
            "--id",
            "first",
            "--file-index",
            "2",
            "--executable",
            executable.to_str().unwrap(),
            "--hashes",
            hashes.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let report = json_output(&output);
    assert_eq!(report["guide"]["executable_found"], true);
    assert_eq!(report["guide"]["hashes_placeholder"], false);
    assert_eq!(report["file_index"], 2);
    let files = report["guide"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(
        Path::new(files[1].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        words.canonicalize().unwrap()
    );
    let text = report["text"].as_str().unwrap();
    let rerun = text.lines().last().unwrap();
    // Execute the generated subcommand/options through the real CLI parser.
    // The sample hash path is a single whitespace-free placeholder on both shells.
    let rerun_args: Vec<_> = rerun.split_whitespace().skip(1).collect();
    let rerun_output = cli(&config, &rerun_args);
    assert!(
        rerun_output.status.success(),
        "{}",
        String::from_utf8_lossy(&rerun_output.stderr)
    );
    assert!(text.contains(if cfg!(windows) {
        "O''Brien $words.txt"
    } else {
        "O'\"'\"'Brien $words.txt"
    }));
    assert!(text.contains("capture file.hc22000"));
    assert!(text.contains(if cfg!(windows) {
        "--resume-from $session"
    } else {
        "--resume-from \"$session\""
    }));
    assert!(text.contains("first-2-results.json"));
    assert!(!ready.join("first-2-results.json").exists());
}

#[test]
fn gpu_guide_cli_explains_missing_files_and_rejects_invalid_selection() {
    let (temp, config, _) = fixture();
    let output = cli(&config, &["wifi-gpu", "--id", "first"]);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("No unpacked files"));
    assert!(!text.contains("& $gpu recover"));
    assert!(!temp.path().join("library/first").exists());
    import_fixture(&config, "first", true);
    assert_eq!(
        cli(&config, &["wifi-gpu", "--id", "first", "--file-index", "0"])
            .status
            .code(),
        Some(2)
    );
    let bad_index = cli(
        &config,
        &["wifi-gpu", "--id", "first", "--file-index", "2", "--json"],
    );
    assert_eq!(bad_index.status.code(), Some(1));
    assert_eq!(json_output(&bad_index)["ok"], false);
}

#[test]
fn gpu_guide_rejects_a_file_where_the_ready_directory_should_be() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "first", false);
    let ready = temp.path().join("library/first/ready");
    fs::write(&ready, b"not a directory").unwrap();
    let output = cli(&config, &["wifi-gpu", "--id", "first", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        json_output(&output)["error"]
            .as_str()
            .unwrap()
            .contains("Expected an extracted directory")
    );
    assert_eq!(fs::read(ready).unwrap(), b"not a directory");
}

#[test]
fn direct_executable_uses_its_adjacent_catalog_from_another_directory() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("portable app");
    let unrelated = temp.path().join("other working folder");
    fs::create_dir(&bundle).unwrap();
    fs::create_dir(&unrelated).unwrap();
    let exe = bundle.join("wifi-wordlists.exe");
    fs::copy(env!("CARGO_BIN_EXE_wifi-wordlists"), &exe).unwrap();
    fs::write(bundle.join("catalog.toml"), include_str!("../catalog.toml")).unwrap();
    let output = Command::new(&exe)
        .current_dir(&unrelated)
        .arg("check")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("portable app"));
    assert!(!bundle.join("library").exists());
    assert!(!unrelated.join("library").exists());
}

#[test]
fn release_layout_finds_its_catalog_without_depending_on_working_directory() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("portable bundle");
    let bin = bundle.join("bin");
    let share = bundle.join("share/wifi-wordlists");
    let unrelated = temp.path().join("unrelated");
    for path in [&bin, &share, &unrelated] {
        fs::create_dir_all(path).unwrap();
    }
    let exe = bin.join("wifi-wordlists.exe");
    fs::copy(env!("CARGO_BIN_EXE_wifi-wordlists"), &exe).unwrap();
    fs::write(share.join("catalog.toml"), include_str!("../catalog.toml")).unwrap();
    let bad_config = unrelated.join("catalog.toml");
    fs::write(&bad_config, "invalid catalog").unwrap();
    let output = Command::new(&exe)
        .current_dir(&unrelated)
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        Path::new(json_output(&output)["config"].as_str().unwrap()),
        share.join("catalog.toml").canonicalize().unwrap()
    );
    assert!(!share.join("library").exists());
    let explicit = Command::new(&exe)
        .current_dir(&unrelated)
        .arg("--config")
        .arg(&bad_config)
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert_eq!(explicit.status.code(), Some(1));
    fs::write(bin.join("catalog.toml"), include_str!("../catalog.toml")).unwrap();
    let adjacent = Command::new(&exe)
        .current_dir(&unrelated)
        .args(["check", "--json"])
        .output()
        .unwrap();
    assert!(adjacent.status.success());
    assert_eq!(
        Path::new(json_output(&adjacent)["config"].as_str().unwrap()),
        bin.join("catalog.toml").canonicalize().unwrap()
    );
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Catalog) {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("catalog.toml");
    let mut catalog = Catalog::parse(include_str!("../catalog.toml")).unwrap();
    let mut entry = catalog.wordlists.remove(0);
    entry.id = "first".into();
    entry.name = "First synthetic list".into();
    entry.filename = "first.txt".into();
    entry.download_bytes = None;
    entry.unpacked_bytes = None;
    let mut second = entry.clone();
    second.id = "second".into();
    second.name = "Second synthetic list".into();
    second.filename = "second.txt".into();
    catalog.wordlists = vec![entry, second];
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    (temp, config, catalog)
}

fn json_output(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "JSON error {e}: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn import_fixture(config: &Path, id: &str, unpack: bool) {
    let source = config.parent().unwrap().join("source words.txt");
    fs::write(&source, b"synthetic-password\n").unwrap();
    let mut args = vec![
        "import",
        "--id",
        id,
        "--file",
        source.to_str().unwrap(),
        "--json",
    ];
    if unpack {
        args.push("--unpack-after");
    }
    let output = cli(config, &args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(json_output(&output)["ok"], true);
    assert_eq!(fs::read(source).unwrap(), b"synthetic-password\n");
}

#[test]
fn option_forms_import_unpack_verify_and_report_ready_paths() {
    let (_temp, config, _) = fixture();
    import_fixture(&config, "first", true);
    let output = cli(&config, &["verify", "--id", "first", "--quiet", "--json"]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(json_output(&output)["results"][0]["status"], "ok");
    let files = cli(
        &config,
        &["paths", "--id", "first", "--ready-files", "--json"],
    );
    assert!(files.status.success());
    let files = json_output(&files);
    let path = Path::new(files["files"][0].as_str().unwrap());
    assert_eq!(fs::read(path).unwrap(), b"synthetic-password\n");
    let plain = cli(&config, &["paths", "--id", "first", "--ready-files"]);
    assert_eq!(
        String::from_utf8(plain.stdout).unwrap().trim(),
        path.to_str().unwrap()
    );
}

#[test]
fn machine_progress_preserves_single_stdout_result_and_reports_short_phases() {
    let (_temp, config, _) = fixture();
    let source = config.parent().unwrap().join("machine-progress.txt");
    fs::write(&source, b"synthetic-password\n").unwrap();
    let output = cli(
        &config,
        &[
            "import",
            "--id",
            "first",
            "--file",
            source.to_str().unwrap(),
            "--unpack-after",
            "--json",
            "--progress-json",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json_output(&output)["ok"], true);
    let events: Vec<serde_json::Value> = String::from_utf8(output.stderr)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for phase in ["Importing", "Verifying archive", "Unpacking"] {
        assert!(
            events.iter().any(|e| e["phase"] == phase),
            "Missing {phase}: {events:?}"
        );
    }
    for event in &events {
        assert_eq!(event["schema_version"], 2);
        assert_eq!(event["type"], "progress");
        assert!(event["bytes_per_second"].as_f64().unwrap().is_finite());
        assert!(event["done"].as_u64().is_some());
        assert!(event["total"].is_null() || event["total"].as_u64().is_some());
        assert_eq!(event["unit"], "bytes");
        assert!(event.get("bytes_done").is_none());
        assert!(event.get("bytes_total").is_none());
    }
    let unpacked = events
        .iter()
        .rev()
        .find(|e| e["phase"] == "Unpacking")
        .unwrap();
    assert_eq!(unpacked["files_done"], 1);
    assert_eq!(unpacked["total_estimated"], false);
    assert_eq!(unpacked["done"], unpacked["total"]);
}

#[test]
fn list_filters_and_info_include_publisher_and_local_state() {
    let (_temp, config, _) = fixture();
    import_fixture(&config, "second", true);
    let output = cli(
        &config,
        &["list", "--search", "SECOND", "--state", "ready", "--json"],
    );
    let value = json_output(&output);
    assert_eq!(value["entries"].as_array().unwrap().len(), 1);
    assert_eq!(value["entries"][0]["entry"]["id"], "second");
    let info = json_output(&cli(&config, &["info", "--id", "second", "--json"]));
    assert_eq!(info["info"]["state"], "ready");
    assert!(
        info["info"]["entry"]["source_page"]
            .as_str()
            .unwrap()
            .starts_with("https://")
    );
    assert!(info["info"]["receipt"]["sha256"].as_str().unwrap().len() == 64);
    let missing = json_output(&cli(&config, &["list", "--state", "missing", "--json"]));
    assert_eq!(missing["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn batch_dry_run_is_nonmutating_and_skips_manual_downloads() {
    let (temp, config, mut catalog) = fixture();
    catalog.wordlists[1].url = None;
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    let output = cli(
        &config,
        &["download", "--all", "--unpack-after", "--dry-run", "--json"],
    );
    assert!(output.status.success());
    let value = json_output(&output);
    assert_eq!(value["selected"], 2);
    assert_eq!(value["results"].as_array().unwrap().len(), 3);
    assert_eq!(value["results"][0]["status"], "planned");
    assert_eq!(value["results"][2]["status"], "skipped");
    assert!(!temp.path().join("library").exists());
}

#[test]
fn unknown_batch_id_prevents_all_mutation() {
    let (temp, config, _) = fixture();
    let output = cli(&config, &["unpack", "--id", "first,unknown", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json_output(&output)["ok"], false);
    assert!(!temp.path().join("library").exists());
}

#[test]
fn continue_on_error_processes_next_entry_but_preserves_failure_status() {
    let (_temp, config, _) = fixture();
    import_fixture(&config, "second", false);
    let stopped = cli(&config, &["verify", "--all", "--json"]);
    assert_eq!(stopped.status.code(), Some(1));
    assert_eq!(json_output(&stopped)["processed"], 1);
    let continued = cli(
        &config,
        &["verify", "--all", "--continue-on-error", "--json"],
    );
    assert_eq!(continued.status.code(), Some(1));
    let value = json_output(&continued);
    assert_eq!(value["processed"], 2);
    assert_eq!(value["results"][0]["status"], "error");
    assert_eq!(value["results"][1]["status"], "ok");
}

#[test]
fn continue_on_error_reports_path_validation_failure_without_losing_results() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "second", true);
    fs::write(temp.path().join("library/first"), b"not an entry directory").unwrap();
    let output = cli(
        &config,
        &[
            "unpack",
            "--id",
            "second,first",
            "--skip-existing",
            "--continue-on-error",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let value = json_output(&output);
    assert_eq!(value["results"][0]["status"], "skipped");
    assert_eq!(value["results"][1]["status"], "error");
}

#[test]
fn check_rejects_all_internal_filenames_without_creating_storage() {
    let (temp, config, mut catalog) = fixture();
    for name in [
        "ready",
        "receipt.json",
        "resume.json",
        "download.partial",
        ".wifi-wordlists-entry.json",
        "READY",
        "Receipt.JSON",
    ] {
        catalog.wordlists[0].filename = name.into();
        fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
        let output = cli(&config, &["check", "--json"]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(!temp.path().join("library").exists());
    }
}

#[test]
fn explicitly_selected_manual_download_fails_even_in_dry_run() {
    let (temp, config, mut catalog) = fixture();
    catalog.wordlists[0].url = None;
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    let output = cli(
        &config,
        &["download", "--id", "first", "--dry-run", "--json"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json_output(&output)["results"][0]["status"], "error");
    assert!(!temp.path().join("library").exists());
}

#[test]
fn duplicate_ids_run_only_once_in_requested_order() {
    let (temp, config, _) = fixture();
    let output = cli(
        &config,
        &[
            "verify",
            "--id",
            "second,first",
            "--id",
            "second",
            "--dry-run",
            "--json",
        ],
    );
    assert!(output.status.success());
    let value = json_output(&output);
    assert_eq!(value["selected"], 2);
    assert_eq!(value["results"][0]["id"], "second");
    assert_eq!(value["results"][1]["id"], "first");
    assert!(!temp.path().join("library").exists());
}

#[test]
fn batch_deletion_requires_yes_and_removes_only_the_chosen_kind() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "first", true);
    import_fixture(&config, "second", true);
    let denied = cli(&config, &["delete", "--all", "--kind", "ready", "--json"]);
    assert_eq!(denied.status.code(), Some(1));
    let planned = cli(
        &config,
        &["delete", "--all", "--kind", "ready", "--dry-run", "--json"],
    );
    assert!(planned.status.success());
    assert!(temp.path().join("library/first/ready/first.txt").exists());
    let removed = cli(
        &config,
        &[
            "delete",
            "--id",
            "first,second",
            "--kind",
            "ready",
            "--yes",
            "--json",
        ],
    );
    assert!(removed.status.success());
    for id in ["first", "second"] {
        let path = temp.path().join("library").join(id);
        assert!(!path.join("ready").exists());
        assert!(path.join(format!("{id}.txt")).exists());
    }
}

#[test]
fn storage_override_is_relative_to_invocation_and_does_not_edit_catalog() {
    let (temp, config, _) = fixture();
    let original = fs::read(&config).unwrap();
    let cwd = temp.path().join("another folder");
    fs::create_dir(&cwd).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_wifi-wordlists"))
        .current_dir(&cwd)
        .arg("--config")
        .arg(&config)
        .args(["--storage-dir", "custom library", "check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        Path::new(json_output(&output)["storage_dir"].as_str().unwrap()),
        cwd.join("custom library")
    );
    assert!(!cwd.join("custom library").exists());
    assert_eq!(fs::read(&config).unwrap(), original);
}

#[test]
fn config_init_never_overwrites_and_config_show_is_parseable() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("new catalog.toml");
    let init = cli(
        &config,
        &[
            "config-init",
            "--output",
            config.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(init.status.success());
    let original = fs::read(&config).unwrap();
    let repeated = cli(
        &config,
        &[
            "config-init",
            "--output",
            config.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(repeated.status.code(), Some(1));
    assert_eq!(fs::read(&config).unwrap(), original);
    let show = cli(&config, &["config-show"]);
    Catalog::parse(&String::from_utf8(show.stdout).unwrap()).unwrap();
    assert_eq!(
        json_output(&cli(&config, &["config-show", "--json"]))["catalog"]["wordlists"]
            .as_array()
            .unwrap()
            .len(),
        14
    );
    assert!(!temp.path().join("library").exists());
}

#[test]
fn invalid_options_exit_two_and_never_open_the_menu() {
    let (temp, config, _) = fixture();
    for args in [
        vec!["download"],
        vec!["verify", "--id", "first", "--all"],
        vec!["import", "--id", "first"],
        vec!["delete", "--id", "first", "--kind", "invalid"],
    ] {
        let output = cli(&config, &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(!output.stderr.is_empty());
        assert!(output.stdout.is_empty());
    }
    assert!(!temp.path().join("library").exists());
}

#[test]
fn cli_download_unpack_and_skip_existing_use_one_http_request() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };
    let (temp, config, mut catalog) = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    catalog.wordlists[0].url = Some(format!("http://{}/words", listener.local_addr().unwrap()));
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("server: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 19\r\nETag: \"one\"\r\nConnection: close\r\n\r\nsynthetic-password\n").unwrap();
    });
    let output = cli(
        &config,
        &["download", "--id", "first", "--unpack-after", "--json"],
    );
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(json_output(&output)["results"].as_array().unwrap().len(), 2);
    assert_eq!(
        fs::read(temp.path().join("library/first/ready/first.txt")).unwrap(),
        b"synthetic-password\n"
    );
    let repeat = cli(
        &config,
        &[
            "download",
            "--id",
            "first",
            "--unpack-after",
            "--skip-existing",
            "--json",
        ],
    );
    assert!(repeat.status.success());
    assert!(
        json_output(&repeat)["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "skipped")
    );
}

#[test]
fn ready_file_listing_refuses_a_file_in_place_of_a_directory() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "first", false);
    let ready = temp.path().join("library/first/ready");
    fs::write(&ready, b"not extracted data").unwrap();
    let result = cli(
        &config,
        &["paths", "--id", "first", "--ready-files", "--json"],
    );
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(fs::read(ready).unwrap(), b"not extracted data");
}

#[test]
fn dictionary_skip_existing_completes_paired_sources_then_works_offline() {
    use sha2::{Digest, Sha256};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };
    use wifi_wordlists::catalog::DictionarySource;

    let (temp, config, mut catalog) = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let dic = b"1\nword\n";
    let aff = b"SET UTF-8\n";
    let license = b"Synthetic fixture license\n";
    let entry = &mut catalog.wordlists[0];
    entry.url = Some(format!("{base}/primary-must-not-be-downloaded"));
    entry.sha256 = Some(format!("{:x}", Sha256::digest(dic)));
    entry.dictionary = Some(DictionarySource {
        revision: "0".repeat(40),
        aff_url: format!("{base}/aff"),
        aff_sha256: format!("{:x}", Sha256::digest(aff)),
        license_url: format!("{base}/license"),
        license_sha256: format!("{:x}", Sha256::digest(license)),
    });
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    let source = temp.path().join("input.dic");
    fs::write(&source, dic).unwrap();
    assert!(
        cli(
            &config,
            &[
                "import",
                "--id",
                "first",
                "--file",
                source.to_str().unwrap()
            ]
        )
        .status
        .success()
    );
    let dry = cli(
        &config,
        &[
            "download",
            "--id",
            "first",
            "--skip-existing",
            "--dry-run",
            "--json",
        ],
    );
    assert!(dry.status.success());
    assert_eq!(json_output(&dry)["results"][0]["status"], "planned");
    assert!(!temp.path().join("library/first/.sources").exists());
    let server = thread::spawn(move || {
        for (expected, body) in [("/aff", aff.as_slice()), ("/license", license.as_slice())] {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("server: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            assert!(String::from_utf8_lossy(&request).starts_with(&format!("GET {expected} ")));
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        }
    });
    let args = ["download", "--id", "first", "--skip-existing", "--json"];
    let downloaded = cli(&config, &args);
    server.join().unwrap();
    assert!(
        downloaded.status.success(),
        "{:?}",
        json_output(&downloaded)
    );
    assert_eq!(json_output(&downloaded)["results"][0]["status"], "ok");
    assert!(cli(&config, &args).status.success());
    assert!(cli(&config, &["verify", "--id", "first"]).status.success());
    fs::write(temp.path().join("library/first/first.txt"), b"").unwrap();
    for dry_run in [false, true] {
        let mut args = args.to_vec();
        if dry_run {
            args.push("--dry-run");
        }
        let output = cli(&config, &args);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            json_output(&output)["results"][0]["message"]
                .as_str()
                .unwrap()
                .contains("empty or non-file")
        );
    }
}

#[test]
fn skip_existing_rejects_an_empty_archive_without_touching_it() {
    let (temp, config, _) = fixture();
    import_fixture(&config, "first", false);
    let archive = temp.path().join("library/first/first.txt");
    fs::write(&archive, b"").unwrap();
    for args in [
        vec!["download", "--id", "first", "--skip-existing", "--json"],
        vec![
            "download",
            "--id",
            "first",
            "--skip-existing",
            "--dry-run",
            "--json",
        ],
    ] {
        let output = cli(&config, &args);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(json_output(&output)["results"][0]["status"], "error");
        assert_eq!(fs::metadata(&archive).unwrap().len(), 0);
    }
}

#[test]
fn chained_batch_failure_preserves_the_archive_and_obeys_continue_on_error() {
    for continue_on_error in [false, true] {
        let (temp, config, _) = fixture();
        import_fixture(&config, "first", false);
        import_fixture(&config, "second", false);
        let root = temp.path().join("library");
        let receipt = root.join("first/receipt.json");
        let original_receipt = fs::read(&receipt).unwrap();
        let damaged = root.join("first/first.txt");
        fs::write(&damaged, b"changed after import\n").unwrap();
        let mut args = vec![
            "download",
            "--all",
            "--skip-existing",
            "--unpack-after",
            "--json",
        ];
        if continue_on_error {
            args.push("--continue-on-error");
        }
        let output = cli(&config, &args);
        assert_eq!(output.status.code(), Some(1));
        let report = json_output(&output);
        assert_eq!(report["ok"], false);
        assert_eq!(report["processed"], if continue_on_error { 2 } else { 1 });
        let results = report["results"].as_array().unwrap();
        assert_eq!(results.len(), if continue_on_error { 4 } else { 2 });
        assert_eq!(results[0]["status"], "skipped");
        assert_eq!(results[1]["id"], "first");
        assert_eq!(results[1]["action"], "unpack");
        assert_eq!(results[1]["status"], "error");
        assert!(!root.join("first/ready").exists());
        assert_eq!(fs::read(&receipt).unwrap(), original_receipt);
        assert_eq!(fs::read(damaged).unwrap(), b"changed after import\n");
        if continue_on_error {
            assert_eq!(results[2]["status"], "skipped");
            assert_eq!(results[3]["id"], "second");
            assert_eq!(results[3]["status"], "ok");
            assert_eq!(
                fs::read(root.join("second/ready/second.txt")).unwrap(),
                b"synthetic-password\n"
            );
        } else {
            assert!(!root.join("second/ready").exists());
        }
    }
}

#[test]
fn check_rejects_invalid_gzip_output_before_creating_a_library() {
    let (temp, config, mut catalog) = fixture();
    catalog.wordlists[0].format = wifi_wordlists::catalog::Format::Gzip;
    catalog.wordlists[0].filename = "words .gz".into();
    fs::write(&config, toml::to_string(&catalog).unwrap()).unwrap();
    let output = cli(&config, &["check", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!temp.path().join("library").exists());
}
