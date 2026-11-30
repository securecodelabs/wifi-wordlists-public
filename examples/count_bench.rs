// cargo run --release --example count_bench -- OUTPUT_DIRECTORY [WORDLIST]
// Uses eight bounded windows (64 MiB total); never scans the full input.
use serde_json::json;
use std::{
    fs::File,
    hint::black_box,
    io::{Cursor, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    time::Instant,
};
use wifi_wordlists::candidate_counts::Counter;

fn stream(input: &mut dyn Read, output: &mut dyn Write, count: bool) -> std::io::Result<Counter> {
    let mut buffer = [0; 128 * 1024];
    let mut counter = Counter::default();
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if count {
            counter.update(&buffer[..n]);
        }
        output.write_all(&buffer[..n])?;
    }
    Ok(counter.finish())
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let dir = PathBuf::from(args.get(1).expect("output directory"));
    // Refuse existing directories so this benchmark cannot truncate user files.
    std::fs::create_dir(&dir)?;
    let size = 64 * 1024 * 1024;
    let data = if let Some(path) = args.get(2) {
        let mut f = File::open(path)?;
        let total = f.metadata()?.len();
        if total < size as u64 {
            return Err("WORDLIST must contain at least 64 MiB; omit it for synthetic data".into());
        }
        let window = size / 8;
        let mut data = vec![0; size];
        for i in 0..8 {
            f.seek(SeekFrom::Start((total - window as u64) * i as u64 / 7))?;
            f.read_exact(&mut data[i * window..(i + 1) * window])?;
        }
        data
    } else {
        let mut data = Vec::with_capacity(size + 256);
        let mut index = 0u64;
        while data.len() < size {
            for length in [7, 8, 9, 10, 11, 12, 14, 16, 18, 24, 63, 64] {
                let s = format!("{index:064x}");
                data.extend_from_slice(&s.as_bytes()[64 - length..]);
                data.push(b'\n');
                index += 1;
            }
        }
        data.truncate(size);
        data
    };
    let mut reference = Counter::default();
    reference.update(&data);
    let reference = reference.finish();
    let plain = dir.join("sample.txt");
    let archive = dir.join("sample.7z");
    let output = dir.join("output.tmp");
    File::create(&plain)?.write_all(&data)?;
    println!(
        "{}",
        json!({"phase":"sample","bytes":data.len(),"valid":reference.lengths[8..].iter().sum::<u64>(),"lines":reference.lengths.iter().sum::<u64>()+reference.oversized})
    );
    let mut writer = sevenz_rust2::ArchiveWriter::create(&archive)?;
    writer.push_archive_entry(
        sevenz_rust2::ArchiveEntry::new_file("words.txt"),
        Some(Cursor::new(&data)),
    )?;
    writer.finish()?;
    println!(
        "{}",
        json!({"phase":"compressed","archive_bytes":std::fs::metadata(&archive)?.len()})
    );
    for mode in ["count-memory", "copy", "7z"] {
        let mut times = [Vec::new(), Vec::new()];
        for round in 0..8 {
            for count in if round % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                if mode == "count-memory" && !count {
                    continue;
                }
                let started = Instant::now();
                let result = match mode {
                    "count-memory" => stream(&mut Cursor::new(&data), &mut std::io::sink(), true)?,
                    "copy" => {
                        let mut out = File::create(&output)?;
                        let c = stream(&mut File::open(&plain)?, &mut out, count)?;
                        out.sync_all()?;
                        c
                    }
                    _ => {
                        let mut reader = sevenz_rust2::ArchiveReader::open(
                            &archive,
                            sevenz_rust2::Password::empty(),
                        )?;
                        reader.set_thread_count(2);
                        let mut c = Counter::default();
                        reader.for_each_entries(|_, input| {
                            let mut out = File::create(&output)?;
                            c = stream(input, &mut out, count)?;
                            out.sync_all()?;
                            Ok(true)
                        })?;
                        c
                    }
                };
                let seconds = started.elapsed().as_secs_f64();
                if count {
                    assert_eq!(result.lengths, reference.lengths);
                    assert_eq!(result.oversized, reference.oversized);
                }
                black_box(result);
                if round > 0 {
                    times[usize::from(count)].push(seconds);
                }
            }
        }
        for t in &mut times {
            t.sort_by(f64::total_cmp);
        }
        let base = times[0].get(3).copied();
        let counted = times[1][3];
        println!(
            "{}",
            json!({"mode":mode,"bytes":size,"trials":7,"baseline_seconds":base,"counted_seconds":counted,
            "overhead_percent":base.map(|b|(counted/b-1.0)*100.0),"counted_mb_s":size as f64/counted/1e6,"samples":times})
        );
    }
    Ok(())
}
