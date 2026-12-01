use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    net::TcpListener,
    path::Path,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};
use wifi_wordlists::{
    catalog::{Catalog, Format, Wordlist},
    engine::{Action, Control, run},
    storage::{DeleteKind, Library},
};

fn entry(format: Format) -> Wordlist {
    let mut e = Catalog::parse(include_str!("../catalog.toml"))
        .unwrap()
        .wordlists
        .remove(0);
    e.id = "fixture".into();
    e.name = "Synthetic fixture".into();
    e.format = format;
    e.filename = match format {
        Format::Plain => "words.txt",
        Format::Gzip => "words.txt.gz",
        Format::TarGz => "words.tar.gz",
        Format::Sevenz => "words.7z",
    }
    .into();
    e.download_bytes = None;
    e.unpacked_bytes = Some(100);
    e.max_download_bytes = 1000000;
    e.max_unpacked_bytes = 1000000;
    e.sha256 = None;
    e.md5 = None;
    e
}
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    writer.write_all(data).unwrap();
    writer.finish().unwrap()
}
fn import(lib: &Library, e: &Wordlist, path: &Path) {
    run(
        lib,
        e,
        &Action::Import(path.to_path_buf()),
        &Control::default(),
    )
    .unwrap();
}

#[test]
fn non_file_partial_is_rejected_before_connecting() {
    let temp = tempfile::tempdir().unwrap();
    let (library, _lock) = Library::open(&temp.path().join("library")).unwrap();
    let mut entry = entry(Format::Plain);
    entry.url = Some("http://127.0.0.1:1/no-request-expected".into());
    library.prepare(&entry).unwrap();
    let partial = library.paths(&entry).unwrap().partial;
    fs::create_dir(&partial).unwrap();
    let error = run(&library, &entry, &Action::Download, &Control::default()).unwrap_err();
    assert!(error.to_string().contains("regular file"), "{error:#}");
    #[cfg(unix)]
    {
        fs::remove_dir(&partial).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&partial)
                .status()
                .unwrap()
                .success()
        );
        let error = run(&library, &entry, &Action::Download, &Control::default()).unwrap_err();
        assert!(error.to_string().contains("regular file"), "{error:#}");
    }
}

#[test]
fn all_extraction_formats_publish_exact_counts_without_changing_ready_files() {
    use wifi_wordlists::candidate_counts::{CACHE_FILE, fingerprint};
    let data = b"\xef\xbb\xbfshort\r\npassword\n12345678\r\n\nlastword";
    for format in [Format::Plain, Format::Gzip, Format::TarGz, Format::Sevenz] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        match format {
            Format::Plain => fs::write(&source, data).unwrap(),
            Format::Gzip => fs::write(&source, gzip(data)).unwrap(),
            Format::TarGz => {
                let encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                let mut builder = tar::Builder::new(encoder);
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, "nested/words.txt", data.as_slice())
                    .unwrap();
                fs::write(&source, builder.into_inner().unwrap().finish().unwrap()).unwrap();
            }
            Format::Sevenz => {
                let mut writer = sevenz_rust2::ArchiveWriter::create(&source).unwrap();
                writer
                    .push_archive_entry(
                        sevenz_rust2::ArchiveEntry::new_file("nested/words.txt"),
                        Some(Cursor::new(data)),
                    )
                    .unwrap();
                writer.finish().unwrap();
            }
        }
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let e = entry(format);
        import(&lib, &e, &source);
        run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
        let paths = lib.paths(&e).unwrap();
        let files = lib.ready_files(&e).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read(&files[0]).unwrap(), data);
        let cache = paths.dir.join(CACHE_FILE);
        let validate = || {
            let value: serde_json::Value =
                serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
            let relative = files[0]
                .strip_prefix(&paths.ready)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let record = &value["files"][relative];
            assert_eq!(
                record["fingerprint"],
                fingerprint(&files[0].metadata().unwrap()).unwrap()
            );
            assert_eq!(record["length_counts"][8], 3);
            assert_eq!(record["length_counts"][5], 1);
            assert_eq!(record["length_counts"][0], 1);
            assert_eq!(record["utf16"], false);
        };
        validate();
        // Existing installations opt in explicitly; normal enumeration never scans.
        fs::remove_file(&cache).unwrap();
        assert_eq!(lib.ready_files(&e).unwrap(), files);
        run(&lib, &e, &Action::CountCandidates, &Control::default()).unwrap();
        validate();
        run(
            &lib,
            &e,
            &Action::Delete(DeleteKind::Ready),
            &Control::default(),
        )
        .unwrap();
        assert!(!cache.exists());
        assert!(paths.archive.exists());
    }
}

#[test]
fn cancelling_an_explicit_count_preserves_the_previous_cache_and_installed_data() {
    use wifi_wordlists::candidate_counts::CACHE_FILE;
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let mut e = entry(Format::Plain);
    e.max_download_bytes = 64 * 1024 * 1024;
    e.max_unpacked_bytes = e.max_download_bytes;
    let source = tmp.path().join("source");
    let data = b"password\n".repeat(4_000_000);
    fs::write(&source, &data).unwrap();
    import(&lib, &e, &source);
    run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
    let cache = lib.paths(&e).unwrap().dir.join(CACHE_FILE);
    let before = fs::read(&cache).unwrap();
    let control = Control::default();
    let observed = control.clone();
    let cloned = lib.clone();
    let entry = e.clone();
    let worker = thread::spawn(move || run(&cloned, &entry, &Action::CountCandidates, &control));
    let started = Instant::now();
    while observed.progress.lock().unwrap().done == 0
        && !worker.is_finished()
        && started.elapsed() < Duration::from_secs(5)
    {
        thread::sleep(Duration::from_micros(100));
    }
    observed.cancel.store(true, Ordering::Relaxed);
    assert!(worker.join().unwrap().is_err());
    assert_eq!(fs::read(cache).unwrap(), before);
    assert_eq!(
        fs::metadata(&lib.ready_files(&e).unwrap()[0])
            .unwrap()
            .len(),
        data.len() as u64
    );
}

struct Response {
    code: u16,
    headers: String,
    body: Vec<u8>,
}
fn server(responses: Vec<Response>) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let handle = thread::spawn(move || {
        let mut requests = Vec::new();
        for response in responses {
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
                    Err(e) => panic!("server accept: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
                assert!(request.len() < 16384);
            }
            requests.push(String::from_utf8(request).unwrap().to_ascii_lowercase());
            let header = format!(
                "HTTP/1.1 {} Test\r\nConnection: close\r\n{}\r\n",
                response.code, response.headers
            );
            stream.write_all(header.as_bytes()).unwrap();
            stream.write_all(&response.body).unwrap();
        }
        requests
    });
    (format!("http://{addr}/words"), handle)
}

#[test]
fn download_with_checksum_and_no_overwrite() {
    let data = b"password123\nfixture456\n";
    let (url, server) = server(vec![Response {
        code: 200,
        headers: format!("Content-Length: {}\r\nETag: \"one\"\r\n", data.len()),
        body: data.to_vec(),
    }]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    e.sha256 = Some(format!("{:x}", Sha256::digest(data)));
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    let p = lib.paths(&e).unwrap();
    assert_eq!(fs::read(&p.archive).unwrap(), data);
    assert!(!p.partial.exists());
    assert!(lib.state(&e).unwrap().receipt.is_some());
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    server.join().unwrap();
}

#[test]
fn interrupted_response_resumes_from_validated_range() {
    let data = b"abcdefghij";
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: "Content-Length: 10\r\nETag: \"one\"\r\n".into(),
            body: data[..5].to_vec(),
        },
        Response {
            code: 206,
            headers: "Content-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"one\"\r\n".into(),
            body: data[5..].to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    let p = lib.paths(&e).unwrap();
    assert_eq!(fs::read(&p.partial).unwrap(), &data[..5]);
    assert!(!p.archive.exists());
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    assert_eq!(fs::read(p.archive).unwrap(), data);
    let requests = server.join().unwrap();
    assert!(requests[1].contains("range: bytes=5-"));
    assert!(requests[1].contains("if-range: \"one\""));
}

#[test]
fn ignored_range_restarts_without_appending() {
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: "Content-Length: 10\r\nETag: \"one\"\r\n".into(),
            body: b"stale".to_vec(),
        },
        Response {
            code: 200,
            headers: "Content-Length: 8\r\nETag: \"two\"\r\n".into(),
            body: b"newwords".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().archive).unwrap(),
        b"newwords"
    );
    server.join().unwrap();
}

#[test]
fn invalid_range_preserves_partial() {
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: "Content-Length: 10\r\nETag: \"one\"\r\n".into(),
            body: b"first".to_vec(),
        },
        Response {
            code: 206,
            headers: "Content-Length: 6\r\nContent-Range: bytes 4-9/10\r\nETag: \"one\"\r\n".into(),
            body: b"wrong!".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    let p = lib.paths(&e).unwrap();
    assert_eq!(fs::read(p.partial).unwrap(), b"first");
    assert!(!p.archive.exists());
    server.join().unwrap();
}

#[test]
fn checksum_failure_not_published() {
    let (url, server) = server(vec![Response {
        code: 200,
        headers: "Content-Length: 8\r\n".into(),
        body: b"badwords".to_vec(),
    }]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    e.sha256 = Some("0".repeat(64));
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    assert!(!lib.paths(&e).unwrap().archive.exists());
    server.join().unwrap();
}

#[test]
fn html_and_oversize_responses_rejected() {
    for (headers, body, limit) in [
        (
            "Content-Length: 13\r\nContent-Type: text/html\r\n",
            b"<html></html>".as_slice(),
            100,
        ),
        ("Content-Length: 8\r\n", b"12345678".as_slice(), 4),
    ] {
        let (url, server) = server(vec![Response {
            code: 200,
            headers: headers.into(),
            body: body.to_vec(),
        }]);
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _guard) = Library::open(tmp.path()).unwrap();
        let mut e = entry(Format::Plain);
        e.url = Some(url);
        e.max_download_bytes = limit;
        assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
        assert!(!lib.paths(&e).unwrap().archive.exists());
        server.join().unwrap();
    }
}

#[test]
fn plain_and_gzip_import_unpack_and_delete() {
    for format in [Format::Plain, Format::Gzip] {
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("original");
        let data = b"abc12345\r\n Space+8 \n";
        fs::write(
            &original,
            if format == Format::Gzip {
                gzip(data)
            } else {
                data.to_vec()
            },
        )
        .unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("library")).unwrap();
        let e = entry(format);
        import(&lib, &e, &original);
        run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
        let p = lib.paths(&e).unwrap();
        assert_eq!(fs::read(p.ready.join("words.txt")).unwrap(), data);
        assert!(run(&lib, &e, &Action::Unpack, &Control::default()).is_err());
        lib.delete(&e, DeleteKind::Archive).unwrap();
        assert!(p.ready.is_dir());
        assert!(!p.archive.exists());
        assert!(original.exists());
        lib.delete(&e, DeleteKind::Ready).unwrap();
        assert!(!p.ready.exists());
        assert!(original.exists());
    }
}

fn tar_bytes(names: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data, link) in names {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(data.len() as u64);
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        if *link {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("../../outside").unwrap();
        }
        header.set_cksum();
        builder.append(&header, Cursor::new(data)).unwrap();
    }
    gzip(&builder.into_inner().unwrap())
}

#[test]
fn tar_extracts_nested_regular_files() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    fs::write(
        &source,
        tar_bytes(&[("nested/words.txt", b"password1\n", false)]),
    )
    .unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::TarGz);
    import(&lib, &e, &source);
    run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().ready.join("nested/words.txt")).unwrap(),
        b"password1\n"
    );
}

#[test]
fn plain_unpack_uses_actual_size_instead_of_a_catalog_estimate_or_limit() {
    for estimate in [None, Some(u64::MAX)] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        fs::write(&source, b"synthetic-password\n").unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let mut e = entry(Format::Plain);
        e.unpacked_bytes = estimate;
        e.max_unpacked_bytes = u64::MAX;
        import(&lib, &e, &source);
        run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
        assert_eq!(
            fs::read(lib.paths(&e).unwrap().ready.join(&e.filename)).unwrap(),
            fs::read(source).unwrap()
        );
    }
}

#[test]
fn plain_unpack_still_enforces_the_output_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    fs::write(&source, b"synthetic-password\n").unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let mut e = entry(Format::Plain);
    e.max_unpacked_bytes = 5;
    import(&lib, &e, &source);
    assert!(run(&lib, &e, &Action::Unpack, &Control::default()).is_err());
    assert!(!lib.paths(&e).unwrap().ready.exists());
    assert_eq!(fs::read(source).unwrap(), b"synthetic-password\n");
}

#[test]
fn concatenated_gzip_members_are_combined_and_the_final_member_is_checked() {
    for ending in ["valid", "crc", "truncated"] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let mut payload = gzip(b"first-password\n");
        payload.extend(gzip(b"second-password\n"));
        if ending == "crc" {
            let crc = payload.len() - 8;
            payload[crc] ^= 0xff;
        } else if ending == "truncated" {
            payload.truncate(payload.len() - 4);
        }
        fs::write(&source, &payload).unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let e = entry(Format::Gzip);
        import(&lib, &e, &source);
        let p = lib.paths(&e).unwrap();
        let result = run(&lib, &e, &Action::Unpack, &Control::default());
        if ending == "valid" {
            result.unwrap();
            assert_eq!(
                fs::read(p.ready.join("words.txt")).unwrap(),
                b"first-password\nsecond-password\n"
            );
        } else {
            assert!(result.is_err(), "{ending}");
            assert!(!p.ready.exists());
            assert!(!fs::read_dir(&p.dir).unwrap().any(|f| {
                f.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".unpacking-")
            }));
        }
        assert_eq!(fs::read(p.archive).unwrap(), payload);
        assert_eq!(fs::read(source).unwrap(), payload);
    }
}

#[test]
fn tar_gzip_trailer_is_checked_after_the_last_file() {
    for ending in ["crc", "truncated", "garbage"] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let mut payload = tar_bytes(&[("words.txt", b"synthetic-password\n", false)]);
        match ending {
            "crc" => {
                let crc = payload.len() - 8;
                payload[crc] ^= 0xff;
            }
            "truncated" => {
                payload.truncate(payload.len() - 4);
            }
            _ => payload.extend(gzip(b"unexpected trailing data")),
        }
        fs::write(&source, payload).unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let e = entry(Format::TarGz);
        import(&lib, &e, &source);
        assert!(
            run(&lib, &e, &Action::Unpack, &Control::default()).is_err(),
            "{ending}"
        );
        let p = lib.paths(&e).unwrap();
        assert!(!p.ready.exists());
        assert!(!fs::read_dir(&p.dir).unwrap().any(|f| {
            f.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".unpacking-")
        }));
        assert_eq!(fs::read(p.archive).unwrap(), fs::read(source).unwrap());
    }
}

#[test]
fn tar_refuses_traversal_links_and_case_collisions() {
    for entries in [
        vec![("../outside", b"bad".as_slice(), false)],
        vec![("link", b"".as_slice(), true)],
        vec![
            ("One.txt", b"one".as_slice(), false),
            ("one.txt", b"two".as_slice(), false),
        ],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        fs::write(&source, tar_bytes(&entries)).unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let e = entry(Format::TarGz);
        import(&lib, &e, &source);
        assert!(run(&lib, &e, &Action::Unpack, &Control::default()).is_err());
        assert!(!lib.paths(&e).unwrap().ready.exists());
        assert!(!tmp.path().join("outside").exists());
        assert!(!fs::read_dir(lib.paths(&e).unwrap().dir).unwrap().any(|p| {
            p.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".unpacking-")
        }));
    }
}

#[test]
fn gzip_crc_and_expansion_limit() {
    for corrupt in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let mut payload = gzip(&[b'x'; 5000]);
        if corrupt {
            let i = payload.len() - 8;
            payload[i] ^= 0xff;
        }
        fs::write(&source, payload).unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let mut e = entry(Format::Gzip);
        if !corrupt {
            e.max_unpacked_bytes = 100;
        }
        import(&lib, &e, &source);
        assert!(run(&lib, &e, &Action::Unpack, &Control::default()).is_err());
        assert!(!lib.paths(&e).unwrap().ready.exists());
    }
}

#[test]
fn sevenz_extracts_and_rejects_traversal() {
    for name in ["nested/words.txt", "../escape.txt"] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.7z");
        let mut writer = sevenz_rust2::ArchiveWriter::create(&source).unwrap();
        writer
            .push_archive_entry(
                sevenz_rust2::ArchiveEntry::new_file(name),
                Some(Cursor::new(b"synthetic-pass\n")),
            )
            .unwrap();
        writer.finish().unwrap();
        let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
        let e = entry(Format::Sevenz);
        import(&lib, &e, &source);
        let result = run(&lib, &e, &Action::Unpack, &Control::default());
        if name.starts_with("..") {
            assert!(result.is_err());
            assert!(!lib.paths(&e).unwrap().ready.exists());
        } else {
            result.unwrap();
            assert_eq!(
                fs::read(lib.paths(&e).unwrap().ready.join(name)).unwrap(),
                b"synthetic-pass\n"
            );
        }
    }
}

#[test]
fn cancelled_work_preserves_original() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    fs::write(&source, b"test-password\n").unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::Plain);
    let control = Control::default();
    control.cancel.store(true, Ordering::Relaxed);
    assert!(run(&lib, &e, &Action::Import(source.clone()), &control).is_err());
    assert!(source.exists());
    assert!(!lib.paths(&e).unwrap().archive.exists());
}

#[test]
fn detects_local_archive_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    fs::write(&source, b"test-password\n").unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::Plain);
    import(&lib, &e, &source);
    fs::write(lib.paths(&e).unwrap().archive, b"modified-password\n").unwrap();
    assert!(run(&lib, &e, &Action::Unpack, &Control::default()).is_err());
    assert!(!lib.paths(&e).unwrap().ready.exists());
}

#[test]
fn unowned_or_mismatched_directory_is_never_modified() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let e = entry(Format::Plain);
    let paths = lib.paths(&e).unwrap();
    fs::create_dir(&paths.dir).unwrap();
    fs::write(&paths.archive, b"unrelated data").unwrap();
    assert!(lib.prepare(&e).is_err());
    assert!(lib.delete(&e, DeleteKind::All).is_err());
    assert!(
        run(
            &lib,
            &e,
            &Action::Delete(DeleteKind::All),
            &Control::default()
        )
        .is_err()
    );
    assert_eq!(fs::read(&paths.archive).unwrap(), b"unrelated data");
    fs::write(
        paths.dir.join(".wifi-wordlists-entry.json"),
        br#"{"schema_version":2,"id":"different"}"#,
    )
    .unwrap();
    assert!(lib.prepare(&e).is_err());
    assert!(lib.delete(&e, DeleteKind::All).is_err());
    assert_eq!(fs::read(&paths.archive).unwrap(), b"unrelated data");
}

#[test]
fn missing_resume_validator_restarts_the_download() {
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: "Content-Length: 10\r\n".into(),
            body: b"stale".to_vec(),
        },
        Response {
            code: 200,
            headers: "Content-Length: 8\r\n".into(),
            body: b"newwords".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().archive).unwrap(),
        b"newwords"
    );
    assert!(!server.join().unwrap()[1].contains("range:"));
}

#[test]
fn unsatisfiable_resume_restarts_without_trusting_the_partial() {
    let (url, server) = server(vec![
        Response {
            code: 416,
            headers: "Content-Length: 0\r\nContent-Range: bytes */5\r\n".into(),
            body: vec![],
        },
        Response {
            code: 200,
            headers: "Content-Length: 8\r\n".into(),
            body: b"newwords".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url.clone());
    lib.prepare(&e).unwrap();
    let p = lib.paths(&e).unwrap();
    fs::write(&p.partial, b"stale").unwrap();
    wifi_wordlists::storage::write_json(
        &p.resume,
        &serde_json::json!({"url": url, "validator": "\"old\"", "total": 5}),
    )
    .unwrap();
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    assert_eq!(fs::read(p.archive).unwrap(), b"newwords");
    let requests = server.join().unwrap();
    assert!(requests[0].contains("range: bytes=5-"));
    assert!(!requests[1].contains("range:"));
}

#[test]
fn md5_publisher_checksum_is_checked_before_import_publishes() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    fs::write(&source, b"abc").unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let mut e = entry(Format::Plain);
    e.md5 = Some("00000000000000000000000000000000".into());
    assert!(
        run(
            &lib,
            &e,
            &Action::Import(source.clone()),
            &Control::default()
        )
        .is_err()
    );
    assert!(!lib.paths(&e).unwrap().archive.exists());
    e.md5 = Some("900150983cd24fb0d6963f7d28e17f72".into());
    import(&lib, &e, &source);
    assert_eq!(fs::read(lib.paths(&e).unwrap().archive).unwrap(), b"abc");
}

#[test]
fn cancel_an_active_stream_keeps_only_a_resumable_partial() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/words", listener.local_addr().unwrap());
    let (sent, received) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 524288\r\nETag: \"stream\"\r\nConnection: close\r\n\r\n").unwrap();
        for _ in 0..128 {
            if stream.write_all(&[b'x'; 4096]).is_err() {
                break;
            }
            let _ = sent.send(());
            thread::sleep(Duration::from_millis(5));
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    let control = Control::default();
    let worker_control = control.clone();
    let worker_lib = lib.clone();
    let worker_e = e.clone();
    let worker =
        thread::spawn(move || run(&worker_lib, &worker_e, &Action::Download, &worker_control));
    received.recv_timeout(Duration::from_secs(10)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while control.progress.lock().unwrap().done == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    control.cancel.store(true, Ordering::Relaxed);
    let error = worker.join().unwrap().unwrap_err().to_string();
    assert!(error.contains("Cancelled"), "{error}");
    server.join().unwrap();
    let paths = lib.paths(&e).unwrap();
    assert!(!paths.archive.exists());
    let len = fs::metadata(paths.partial).unwrap().len();
    assert!(len > 0 && len < 524288);
    assert!(paths.resume.exists());
}

#[test]
fn checksum_failure_allows_a_fresh_download_on_retry() {
    let good = b"newwords";
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: "Content-Length: 8\r\nETag: \"one\"\r\n".into(),
            body: b"badwords".to_vec(),
        },
        Response {
            code: 200,
            headers: "Content-Length: 8\r\nETag: \"two\"\r\n".into(),
            body: good.to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    e.sha256 = Some(format!("{:x}", Sha256::digest(good)));
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    let p = lib.paths(&e).unwrap();
    assert!(!p.archive.exists());
    assert!(!p.resume.exists(), "corrupt bytes must not be resumed");
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    assert_eq!(fs::read(p.archive).unwrap(), good);
    assert!(!server.join().unwrap()[1].contains("range:"));
}

#[test]
fn cached_complete_bad_body_is_invalidated_but_cancellation_keeps_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some("http://127.0.0.1:1/unused".into());
    e.sha256 = Some(format!("{:x}", Sha256::digest(b"newwords")));
    lib.prepare(&e).unwrap();
    let p = lib.paths(&e).unwrap();
    fs::write(&p.partial, b"badwords").unwrap();
    wifi_wordlists::storage::write_json(
        &p.resume,
        &serde_json::json!({
            "url": e.url, "validator": "\"old\"", "total": 8
        }),
    )
    .unwrap();
    let cancelled = Control::default();
    cancelled.cancel.store(true, Ordering::Relaxed);
    assert!(run(&lib, &e, &Action::Download, &cancelled).is_err());
    assert!(p.resume.exists());
    let error = run(&lib, &e, &Action::Download, &Control::default()).unwrap_err();
    assert!(error.to_string().contains("SHA-256 mismatch"), "{error:#}");
    assert!(!p.resume.exists());
    assert_eq!(fs::read(p.partial).unwrap(), b"badwords");
    assert!(!p.archive.exists());
}

#[test]
fn invalid_receipts_cannot_rebaseline_a_modified_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::Plain);
    let source = tmp.path().join("source");
    fs::write(&source, b"original").unwrap();
    import(&lib, &e, &source);
    let p = lib.paths(&e).unwrap();
    let valid = fs::read(&p.receipt).unwrap();
    let mut invalid_hash: serde_json::Value = serde_json::from_slice(&valid).unwrap();
    invalid_hash["sha256"] = "not a digest".into();
    let mut invalid_size: serde_json::Value = serde_json::from_slice(&valid).unwrap();
    invalid_size["bytes"] = 0.into();
    fs::write(&p.archive, b"modified").unwrap();
    for bad in [
        b"{broken".to_vec(),
        vec![b' '; 65536],
        serde_json::to_vec(&invalid_hash).unwrap(),
        serde_json::to_vec(&invalid_size).unwrap(),
    ] {
        fs::write(&p.receipt, &bad).unwrap();
        assert!(lib.state(&e).is_err());
        for action in [Action::Verify, Action::Unpack] {
            assert!(run(&lib, &e, &action, &Control::default()).is_err());
            assert_eq!(fs::read(&p.receipt).unwrap(), bad);
            assert!(!p.ready.exists());
        }
    }
    fs::remove_file(&p.receipt).unwrap();
    fs::create_dir(&p.receipt).unwrap();
    assert!(lib.state(&e).is_err());
}

#[test]
fn verification_and_unpack_preserve_import_provenance() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::Plain);
    assert!(e.url.is_some());
    let source = tmp.path().join("source");
    fs::write(&source, b"synthetic-password\n").unwrap();
    import(&lib, &e, &source);
    for action in [Action::Verify, Action::Unpack] {
        run(&lib, &e, &action, &Control::default()).unwrap();
        assert_eq!(
            lib.state(&e).unwrap().receipt.unwrap().source,
            "Local import"
        );
    }
}

#[test]
fn missing_archive_operations_do_not_create_entry_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let e = entry(Format::Plain);
    let p = lib.paths(&e).unwrap();
    for action in [Action::Verify, Action::Unpack] {
        assert!(run(&lib, &e, &action, &Control::default()).is_err());
        assert!(!p.dir.exists());
    }
    for kind in [DeleteKind::Archive, DeleteKind::Ready, DeleteKind::All] {
        run(&lib, &e, &Action::Delete(kind), &Control::default()).unwrap();
        assert!(!p.dir.exists());
    }
}

fn append_tar(builder: &mut tar::Builder<Vec<u8>>, name: &str, kind: tar::EntryType, data: &[u8]) {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(0o644);
    header.set_size(data.len() as u64);
    builder
        .append_data(&mut header, name, Cursor::new(data))
        .unwrap();
}

fn unpack_tar_fixture(
    data: &[u8],
) -> (
    tempfile::TempDir,
    Library,
    wifi_wordlists::storage::LibraryLock,
    Wordlist,
) {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::TarGz);
    let source = tmp.path().join("source");
    fs::write(&source, gzip(data)).unwrap();
    import(&lib, &e, &source);
    (tmp, lib, guard, e)
}

#[test]
fn oversized_pax_metadata_is_rejected_before_extraction() {
    let mut builder = tar::Builder::new(Vec::new());
    let comment = vec![b'x'; 2 * 1024 * 1024];
    builder
        .append_pax_extensions([("comment", comment.as_slice())])
        .unwrap();
    append_tar(
        &mut builder,
        "words.txt",
        tar::EntryType::Regular,
        b"synthetic\n",
    );
    let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
    let error = run(&lib, &e, &Action::Unpack, &Control::default()).unwrap_err();
    assert!(format!("{error:#}").contains("metadata limit"), "{error:#}");
    assert!(!lib.paths(&e).unwrap().ready.exists());
}

#[test]
fn normal_gnu_and_pax_long_paths_still_unpack() {
    let mut builder = tar::Builder::new(Vec::new());
    let gnu_name = format!("{}/gnu.txt", "g".repeat(110));
    append_tar(&mut builder, &gnu_name, tar::EntryType::Regular, b"gnu\n");
    let pax_name = format!("{}/pax.txt", "p".repeat(110));
    builder
        .append_pax_extensions([("path", pax_name.as_bytes())])
        .unwrap();
    append_tar(&mut builder, "short.txt", tar::EntryType::Regular, b"pax\n");
    let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
    run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
    let ready = lib.paths(&e).unwrap().ready;
    assert_eq!(fs::read(ready.join(gnu_name)).unwrap(), b"gnu\n");
    assert_eq!(fs::read(ready.join(pax_name)).unwrap(), b"pax\n");
}

#[test]
fn tar_directory_payload_is_rejected() {
    for name in [".", "folder"] {
        let mut builder = tar::Builder::new(Vec::new());
        append_tar(
            &mut builder,
            name,
            tar::EntryType::Directory,
            b"hidden payload",
        );
        append_tar(
            &mut builder,
            "words.txt",
            tar::EntryType::Regular,
            b"synthetic\n",
        );
        let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
        let error = run(&lib, &e, &Action::Unpack, &Control::default()).unwrap_err();
        assert!(
            format!("{error:#}").contains("Directory entry has a payload"),
            "{error:#}"
        );
        assert!(!lib.paths(&e).unwrap().ready.exists());
    }
}

#[test]
fn repeated_tar_root_directories_count_towards_entry_limit() {
    let mut builder = tar::Builder::new(Vec::new());
    for _ in 0..10001 {
        append_tar(&mut builder, ".", tar::EntryType::Directory, b"");
    }
    append_tar(
        &mut builder,
        "words.txt",
        tar::EntryType::Regular,
        b"synthetic\n",
    );
    let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
    let error = run(&lib, &e, &Action::Unpack, &Control::default()).unwrap_err();
    assert!(format!("{error:#}").contains("10,000 entries"), "{error:#}");
    assert!(!lib.paths(&e).unwrap().ready.exists());
}

#[test]
fn tar_metadata_budget_does_not_limit_regular_file_data() {
    let data = vec![b'w'; 2 * 1024 * 1024];
    let mut builder = tar::Builder::new(Vec::new());
    append_tar(&mut builder, "large.txt", tar::EntryType::Regular, &data);
    let (_tmp, lib, _guard, mut e) = unpack_tar_fixture(&builder.into_inner().unwrap());
    e.max_unpacked_bytes = data.len() as u64;
    run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().ready.join("large.txt")).unwrap(),
        data
    );
}

#[test]
fn tar_metadata_total_is_bounded_across_entries() {
    let mut builder = tar::Builder::new(Vec::new());
    let comment = vec![b'x'; 512 * 1024];
    for i in 0..65 {
        builder
            .append_pax_extensions([("comment", comment.as_slice())])
            .unwrap();
        append_tar(
            &mut builder,
            &format!("{i}.txt"),
            tar::EntryType::Regular,
            b"word\n",
        );
    }
    let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
    let error = run(&lib, &e, &Action::Unpack, &Control::default()).unwrap_err();
    assert!(format!("{error:#}").contains("metadata limit"), "{error:#}");
    assert!(!lib.paths(&e).unwrap().ready.exists());
}

#[test]
fn local_state_rejects_empty_archives_and_wrong_file_types() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let e = entry(Format::Plain);
    lib.prepare(&e).unwrap();
    let p = lib.paths(&e).unwrap();
    fs::write(&p.archive, b"").unwrap();
    assert!(
        lib.state(&e).is_err(),
        "empty archive must not appear missing"
    );
    lib.delete(&e, DeleteKind::Archive).unwrap();
    for directory in [&p.archive, &p.partial] {
        fs::create_dir(directory).unwrap();
        assert!(lib.state(&e).is_err(), "{}", directory.display());
        lib.delete(&e, DeleteKind::Archive).unwrap();
    }
    fs::write(&p.ready, b"not an extracted directory").unwrap();
    assert!(lib.state(&e).is_err());
    lib.delete(&e, DeleteKind::Ready).unwrap();
    assert_eq!(lib.state(&e).unwrap().label(), "Not downloaded");
    fs::write(&p.partial, b"").unwrap();
    assert!(
        lib.state(&e).is_ok(),
        "an empty in-progress partial is valid"
    );
}

fn cancel_stalled_http(body_started: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/words", listener.local_addr().unwrap());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        if body_started {
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"stall\"\r\nConnection: close\r\n\r\nfirst").unwrap();
        }
        ready_tx.send(()).unwrap();
        // Hold the connection open with no further bytes until the assertion
        // deadline, then release it so even a failed test can join its workers.
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    });
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    let control = Control::default();
    let worker_control = control.clone();
    let worker_lib = lib.clone();
    let worker_entry = e.clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let result = run(
            &worker_lib,
            &worker_entry,
            &Action::Download,
            &worker_control,
        );
        done_tx
            .send(result.map_err(|error| format!("{error:#}")))
            .unwrap();
    });
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    if body_started {
        let deadline = Instant::now() + Duration::from_secs(3);
        while control.progress.lock().unwrap().done == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
    control.cancel.store(true, Ordering::Relaxed);
    let result = done_rx.recv_timeout(Duration::from_secs(3));
    let _ = release_tx.send(());
    server.join().unwrap();
    worker.join().unwrap();
    let error = result
        .expect("cancellation waited for the stalled HTTP request")
        .unwrap_err();
    assert!(error.contains("Cancelled"), "{error}");
    let p = lib.paths(&e).unwrap();
    assert!(!p.archive.exists());
    if body_started {
        assert_eq!(fs::read(p.partial).unwrap(), b"first");
        assert!(p.resume.exists());
    }
}

#[test]
fn cancellation_interrupts_a_stalled_response_header() {
    cancel_stalled_http(false);
}

#[test]
fn cancellation_interrupts_a_stalled_response_body() {
    cancel_stalled_http(true);
}

#[test]
fn slow_redirect_headers_and_body_finish_without_restarting_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/words", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for step in 0..2 {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("accept: {error}"),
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
            requests.push(String::from_utf8(request).unwrap());
            thread::sleep(Duration::from_millis(300));
            if step == 0 {
                stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /slow\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            } else {
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nfirst",
                    )
                    .unwrap();
                thread::sleep(Duration::from_millis(300));
                stream.write_all(b"last\n").unwrap();
            }
        }
        requests
    });
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    let result = run(&lib, &e, &Action::Download, &Control::default());
    let requests = server.join().unwrap();
    result.unwrap();
    assert!(requests[0].starts_with("GET /words "));
    assert!(requests[1].starts_with("GET /slow "));
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().archive).unwrap(),
        b"firstlast\n"
    );
}

#[test]
fn tar_rejects_case_collisions_in_parent_directories() {
    for (one, two) in [
        ("Lists/first.txt", "lists/second.txt"),
        ("Žodžiai/first.txt", "žodžiai/second.txt"),
    ] {
        let mut builder = tar::Builder::new(Vec::new());
        append_tar(&mut builder, one, tar::EntryType::Regular, b"first\n");
        append_tar(&mut builder, two, tar::EntryType::Regular, b"second\n");
        let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
        assert!(
            run(&lib, &e, &Action::Unpack, &Control::default()).is_err(),
            "{one} / {two}"
        );
        let p = lib.paths(&e).unwrap();
        assert!(!p.ready.exists());
        assert!(fs::read_dir(p.dir).unwrap().all(|item| {
            !item
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".unpacking-")
        }));
    }
}

#[test]
fn sevenz_rejects_case_collisions_in_parent_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.7z");
    let mut writer = sevenz_rust2::ArchiveWriter::create(&source).unwrap();
    for name in ["Lists/first.txt", "lists/second.txt"] {
        writer
            .push_archive_entry(
                sevenz_rust2::ArchiveEntry::new_file(name),
                Some(Cursor::new(b"synthetic\n")),
            )
            .unwrap();
    }
    writer.finish().unwrap();
    let (lib, _guard) = Library::open(&tmp.path().join("lib")).unwrap();
    let e = entry(Format::Sevenz);
    import(&lib, &e, &source);
    assert!(run(&lib, &e, &Action::Unpack, &Control::default()).is_err());
    assert!(!lib.paths(&e).unwrap().ready.exists());
}

const MODIFIED: &str = "Wed, 21 Oct 2015 07:28:00 GMT";
const RESPONSE_DATE: &str = "Wed, 21 Oct 2015 07:30:00 GMT";

#[test]
fn date_resume_accepts_a_new_strong_etag_for_the_same_resource() {
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: format!(
                "Content-Length: 10\r\nLast-Modified: {MODIFIED}\r\nDate: {RESPONSE_DATE}\r\n"
            ),
            body: b"first".to_vec(),
        },
        Response {
            code: 206,
            headers: format!(
                "Content-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"one\"\r\nLast-Modified: {MODIFIED}\r\nDate: {RESPONSE_DATE}\r\n"
            ),
            body: b"last\n".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    let result = run(&lib, &e, &Action::Download, &Control::default());
    let requests = server.join().unwrap();
    result.unwrap();
    assert!(requests[1].contains(&format!("if-range: {}", MODIFIED.to_ascii_lowercase())));
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().archive).unwrap(),
        b"firstlast\n"
    );
}

#[test]
fn weak_or_malformed_etag_cannot_replace_a_strong_resume_validator() {
    for value in ["W/\"one\"", "W/\"changed\"", "not-quoted"] {
        let (url, server) = server(vec![
            Response {
                code: 200,
                headers: "Content-Length: 10\r\nETag: \"one\"\r\n".into(),
                body: b"first".to_vec(),
            },
            Response {
                code: 206,
                headers: format!(
                    "Content-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: {value}\r\n"
                ),
                body: b"wrong".to_vec(),
            },
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _guard) = Library::open(tmp.path()).unwrap();
        let mut e = entry(Format::Plain);
        e.url = Some(url);
        assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
        let result = run(&lib, &e, &Action::Download, &Control::default());
        server.join().unwrap();
        assert!(result.is_err(), "{value}");
        let p = lib.paths(&e).unwrap();
        assert_eq!(fs::read(p.partial).unwrap(), b"first");
        assert!(!p.archive.exists());
    }
}

#[test]
fn untrusted_response_validators_restart_instead_of_sending_if_range() {
    for headers in [
        "ETag: not-quoted\r\n".to_string(),
        format!("ETag: W/\"weak\"\r\nLast-Modified: {MODIFIED}\r\nDate: {RESPONSE_DATE}\r\n"),
        format!("Last-Modified: {MODIFIED}\r\n"),
        format!("Last-Modified: {MODIFIED}\r\nDate: {MODIFIED}\r\n"),
    ] {
        let (url, server) = server(vec![
            Response {
                code: 200,
                headers: format!("Content-Length: 10\r\n{headers}"),
                body: b"stale".to_vec(),
            },
            Response {
                code: 200,
                headers: "Content-Length: 8\r\n".into(),
                body: b"newwords".to_vec(),
            },
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _guard) = Library::open(tmp.path()).unwrap();
        let mut e = entry(Format::Plain);
        e.url = Some(url);
        assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
        run(&lib, &e, &Action::Download, &Control::default()).unwrap();
        let requests = server.join().unwrap();
        assert!(!requests[1].contains("range:"), "{headers}");
        assert_eq!(
            fs::read(lib.paths(&e).unwrap().archive).unwrap(),
            b"newwords"
        );
    }
}

#[test]
fn legacy_date_resume_without_strength_evidence_restarts_safely() {
    let (url, server) = server(vec![Response {
        code: 200,
        headers: "Content-Length: 8\r\n".into(),
        body: b"newwords".to_vec(),
    }]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url.clone());
    lib.prepare(&e).unwrap();
    let p = lib.paths(&e).unwrap();
    fs::write(&p.partial, b"stale").unwrap();
    wifi_wordlists::storage::write_json(
        &p.resume,
        &serde_json::json!({"url": url, "validator": MODIFIED, "total": 10}),
    )
    .unwrap();
    run(&lib, &e, &Action::Download, &Control::default()).unwrap();
    assert!(!server.join().unwrap()[0].contains("range:"));
    assert_eq!(fs::read(p.archive).unwrap(), b"newwords");
}

#[test]
fn changed_last_modified_is_rejected_even_when_a_new_etag_is_available() {
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: format!(
                "Content-Length: 10\r\nLast-Modified: {MODIFIED}\r\nDate: {RESPONSE_DATE}\r\n"
            ),
            body: b"first".to_vec(),
        },
        Response {
            code: 206,
            headers: format!(
                "Content-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"new\"\r\nLast-Modified: Wed, 21 Oct 2015 07:29:00 GMT\r\nDate: {RESPONSE_DATE}\r\n"
            ),
            body: b"wrong".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    let result = run(&lib, &e, &Action::Download, &Control::default());
    server.join().unwrap();
    assert!(result.is_err());
    let p = lib.paths(&e).unwrap();
    assert_eq!(fs::read(p.partial).unwrap(), b"first");
    assert!(!p.archive.exists());
}

#[test]
fn newly_received_etag_is_saved_for_the_next_resume() {
    let (url, server) = server(vec![
        Response {
            code: 200,
            headers: format!(
                "Content-Length: 12\r\nLast-Modified: {MODIFIED}\r\nDate: {RESPONSE_DATE}\r\n"
            ),
            body: b"abcd".to_vec(),
        },
        Response {
            code: 206,
            headers: format!(
                "Content-Length: 8\r\nContent-Range: bytes 4-11/12\r\nETag: \"one\"\r\nLast-Modified: {MODIFIED}\r\n"
            ),
            body: b"efgh".to_vec(),
        },
        Response {
            code: 206,
            headers: "Content-Length: 4\r\nContent-Range: bytes 8-11/12\r\nETag: \"one\"\r\n"
                .into(),
            body: b"ijkl".to_vec(),
        },
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let (lib, _guard) = Library::open(tmp.path()).unwrap();
    let mut e = entry(Format::Plain);
    e.url = Some(url);
    for _ in 0..2 {
        assert!(run(&lib, &e, &Action::Download, &Control::default()).is_err());
    }
    let result = run(&lib, &e, &Action::Download, &Control::default());
    let requests = server.join().unwrap();
    result.unwrap();
    assert!(requests[1].contains(&format!("if-range: {}", MODIFIED.to_ascii_lowercase())));
    assert!(requests[2].contains("if-range: \"one\""));
    assert_eq!(
        fs::read(lib.paths(&e).unwrap().archive).unwrap(),
        b"abcdefghijkl"
    );
}

#[test]
fn explicit_directory_header_can_follow_an_implicit_parent() {
    let mut builder = tar::Builder::new(Vec::new());
    append_tar(
        &mut builder,
        "Lists/first.txt",
        tar::EntryType::Regular,
        b"first\n",
    );
    append_tar(&mut builder, "Lists", tar::EntryType::Directory, b"");
    append_tar(
        &mut builder,
        "Lists/second.txt",
        tar::EntryType::Regular,
        b"second\n",
    );
    let (_tmp, lib, _guard, e) = unpack_tar_fixture(&builder.into_inner().unwrap());
    run(&lib, &e, &Action::Unpack, &Control::default()).unwrap();
    let ready = lib.paths(&e).unwrap().ready;
    assert_eq!(fs::read(ready.join("Lists/first.txt")).unwrap(), b"first\n");
    assert_eq!(
        fs::read(ready.join("Lists/second.txt")).unwrap(),
        b"second\n"
    );
}
