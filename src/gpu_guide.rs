//! Generate native-shell examples from local paths. This module never launches recovery.
use crate::{catalog::Wordlist, storage::Library};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct GpuGuide {
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
    pub executable_found: bool,
    pub hashes: PathBuf,
    pub hashes_placeholder: bool,
    pub files: Vec<PathBuf>,
}

// Single-quoted PowerShell literals do not expand $, backticks or subexpressions.
// PowerShell also recognizes typographic single quotes as quote characters.
fn quote(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        "Control characters in a command path"
    );
    let mut result = String::from("'");
    for c in value.chars() {
        result.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            result.push(c);
        }
    }
    result.push('\'');
    Ok(result)
}

fn quote_posix(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        "Control characters in a command path"
    );
    Ok(format!("'{}'", value.replace('\'', "'\"'\"'")))
}

fn path_text(path: &Path) -> Result<String> {
    let text = path.to_str().context("Command path is not valid Unicode")?;
    // Friendly spelling for canonical Windows paths, including UNC shares.
    Ok(if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(text).to_owned()
    })
}

fn path_quote(path: &Path) -> Result<String> {
    quote(&path_text(path)?)
}

fn discover(config: &Path, app: &Path) -> PathBuf {
    let candidates: Vec<PathBuf> = config
        .parent()
        .into_iter()
        .chain(
            app.parent()
                .into_iter()
                .flat_map(|dir| dir.ancestors().take(4)),
        )
        .filter_map(Path::parent)
        .map(|parent| {
            parent.join(if cfg!(windows) {
                "wifi-gpu-public/build/wifi-gpu.exe"
            } else {
                "wifi-gpu-public/build/wifi-gpu"
            })
        })
        .chain(app.parent().map(|dir| {
            dir.join(if cfg!(windows) {
                "wifi-gpu.exe"
            } else {
                "wifi-gpu"
            })
        }))
        .collect();
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .or_else(|| candidates.into_iter().next())
        .unwrap_or_else(|| {
            PathBuf::from(if cfg!(windows) {
                "wifi-gpu-public/build/wifi-gpu.exe"
            } else {
                "wifi-gpu-public/build/wifi-gpu"
            })
        })
}

impl GpuGuide {
    pub fn load(
        library: &Library,
        entry: &Wordlist,
        config: &Path,
        executable: Option<&Path>,
        hashes: Option<&Path>,
    ) -> Result<Self> {
        let app = std::env::current_exe().context("Cannot locate wifi-wordlists executable")?;
        let executable = match executable {
            Some(path) => std::path::absolute(path)?,
            None => discover(config, &app),
        };
        let hashes_placeholder = hashes.is_none();
        let hashes = match hashes {
            Some(path) => std::path::absolute(path)?,
            None => PathBuf::from(if cfg!(windows) {
                r"C:\path\your-capture.hc22000"
            } else {
                "/path/your-capture.hc22000"
            }),
        };
        ensure!(
            entry.dictionary.is_none(),
            "Prepare this Hunspell dictionary explicitly and use its registered text file with wifi-gpu"
        );
        let files = library.ready_files(entry)?;
        Ok(Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            executable_found: executable.is_file(),
            executable,
            hashes,
            hashes_placeholder,
            files,
        })
    }

    /// Index is zero-based internally; the UI/CLI display one-based file numbers.
    pub fn text(&self, index: usize) -> Result<String> {
        if cfg!(windows) {
            self.text_powershell(index)
        } else {
            self.text_posix(index)
        }
    }

    fn text_posix(&self, index: usize) -> Result<String> {
        ensure!(
            index == 0 || index < self.files.len(),
            "File index outside available ready files"
        );
        let mut lines = vec![
            format!("Use with wifi-gpu: {} ({})", self.name, self.id),
            "Run these commands in Bash. This guide does not start recovery.".into(),
        ];
        if self.files.is_empty() {
            lines.push(
                "No unpacked files are available. Download or Import, then Unpack to ready/."
                    .into(),
            );
            return Ok(lines.join("\n\n"));
        }
        if !self.executable_found {
            lines.push("wifi-gpu was not found; set $gpu to the installed executable and retain its kernels directory.".into());
        }
        if self.hashes_placeholder {
            lines.push(
                "Replace the $hashes placeholder with your converted HC22000 capture.".into(),
            );
        }
        lines.push(format!(
            "File {} of {}: {}",
            index + 1,
            self.files.len(),
            path_text(&self.files[index])?
        ));
        let stem = format!("{}-{}", self.id, index + 1);
        lines.push(format!(
            "gpu={}\nhashes={}\nwords={}\nresult={}\nsession={}",
            quote_posix(&path_text(&self.executable)?)?,
            quote_posix(&path_text(&self.hashes)?)?,
            quote_posix(&path_text(&self.files[index])?)?,
            quote_posix(&format!("./{stem}-results.json"))?,
            quote_posix(&format!("./{stem}.session"))?
        ));
        lines.push(
            r#""$gpu" devices
"$gpu" inspect --hashes "$hashes"
"$gpu" recover --mode wordlist --hashes "$hashes" --wordlist "$words" --results-file "$result" --checkpoint-file "$session""#
                .into(),
        );
        lines.push("Ctrl+C saves progress. Resume with the original files:".into());
        lines.push(r#""$gpu" recover --mode wordlist --hashes "$hashes" --wordlist "$words" --results-file "$result" --resume-from "$session""#.into());
        lines.push(r#"Alternative runtimes: --backend opencl, or --backend cpu. For example:
"$gpu" recover --mode wordlist --backend cpu --hashes "$hashes" --wordlist "$words" --results-file "$result" --checkpoint-file "$session""#.into());
        lines.push("Use 8-63-byte candidates, one per line; UTF-16 is rejected. Exit codes: 0 recovered, 1 error, 2 exhausted, 3 interrupted, 4 limit.".into());
        lines.push(format!("To print copyable text after exiting the menu (repeat --config/--storage-dir if using overrides):\nwifi-wordlists wifi-gpu --id {} --file-index {} --hashes /path/your-capture.hc22000", self.id,index+1));
        Ok(lines.join("\n\n"))
    }

    fn text_powershell(&self, index: usize) -> Result<String> {
        ensure!(
            index == 0 || index < self.files.len(),
            "File index outside available ready files"
        );
        let mut lines = vec![
            format!("Use with wifi-gpu: {} ({})", self.name, self.id),
            "Run the commands below in PowerShell. This guide does not start recovery.".into(),
        ];
        if self.files.is_empty() {
            lines.push("No unpacked files are available. Return to Actions: Download (or Import for a manual source), then Unpack to ready/. Reopen this guide afterwards.".into());
            return Ok(lines.join("\n\n"));
        }
        lines.push(format!(
            "File {} of {}: {}",
            index + 1,
            self.files.len(),
            path_text(&self.files[index])?
        ));
        lines.push("Use a text wordlist with one password per line. For multi-file archives, choose the intended list; README/binary files are not wordlists. wifi-gpu accepts 8-63-byte candidates and rejects UTF-16.".into());
        if !self.executable_found {
            lines.push("wifi-gpu.exe was not found at the suggested location. Set $gpu to your installed executable; keep its kernels directory alongside it.".into());
        }
        if self.hashes_placeholder {
            lines.push("Replace the $hashes placeholder with your HC22000 capture file. PCAP/PCAPNG must be converted first using wifi-cap2hashcat.".into());
        }
        lines.push("1. Set paths. Results/session are created in the current PowerShell directory. Choose fresh output names for a new run; existing output is not overwritten automatically.".into());
        let stem = format!("{}-{}", self.id, index + 1);
        lines.push(format!(
            "$gpu = {}\n$hashes = {}\n$words = {}\n$result = {}\n$session = {}",
            path_quote(&self.executable)?,
            path_quote(&self.hashes)?,
            path_quote(&self.files[index])?,
            quote(&format!(".\\{stem}-results.json"))?,
            quote(&format!(".\\{stem}.session"))?
        ));
        lines.push("2. Check available Vulkan devices and inspect the capture:".into());
        lines.push("& $gpu devices\n& $gpu inspect --hashes $hashes".into());
        lines.push("3. Start wordlist recovery (Vulkan is the default):".into());
        lines.push(
            "& $gpu recover --mode wordlist --hashes $hashes --wordlist $words --results-file $result --checkpoint-file $session"
                .into(),
        );
        lines.push("Press Ctrl+C to stop and save progress. To resume, repeat the path assignments and keep the same capture, wordlist and output path:".into());
        lines.push(
            "& $gpu recover --mode wordlist --hashes $hashes --wordlist $words --results-file $result --resume-from $session"
                .into(),
        );
        lines.push("Alternative runtimes: append --backend opencl to the recovery command, or --backend cpu for CPU work. Choose one backend; CPU cannot be combined with GPU options. CPU mode needs no GPU driver.".into());
        lines.push("& $gpu recover --mode wordlist --backend opencl --hashes $hashes --wordlist $words --results-file $result --checkpoint-file $session\n& $gpu recover --mode wordlist --backend cpu --hashes $hashes --wordlist $words --results-file $result --checkpoint-file $session".into());
        lines.push("Exit codes: 0 = all recovered; 1 = error; 2 = candidates exhausted; 3 = Ctrl+C; 4 = configured limit reached. A wordlist can only recover passwords represented by its candidates.".into());
        lines.push(format!("To print copyable text, exit the menu and run this from the wifi-wordlists folder (repeat --config/--storage-dir if using overrides):\n.\\wifi-wordlists.exe wifi-gpu --id {} --file-index {} --hashes 'C:\\path\\your-capture.hc22000'", self.id, index + 1));
        Ok(lines.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn bash_literals_preserve_paths_without_expansion() {
        for value in [
            "/tmp/O'Brien $words`id`.txt",
            "/tmp/$(echo unsafe);file",
            "ordinary path",
        ] {
            let output = std::process::Command::new("bash")
                .args([
                    "-c",
                    &format!("printf '%s' {}", quote_posix(value).unwrap()),
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(String::from_utf8(output.stdout).unwrap(), value);
        }
    }

    fn guide() -> GpuGuide {
        GpuGuide {
            id: "fixture".into(),
            name: "Test list".into(),
            executable: r"C:\tools with spaces\wifi-gpu.exe".into(),
            executable_found: true,
            hashes: r"C:\captures\test.hc22000".into(),
            hashes_placeholder: false,
            files: vec![
                r"C:\lists\one.txt".into(),
                r"C:\lists\nested\O'Brien $words.txt".into(),
            ],
        }
    }

    #[test]
    fn commands_use_the_selected_ready_file_and_preserve_literal_paths() {
        let guide = guide();
        let text = guide.text(1).unwrap();
        assert!(text.contains("File 2 of 2"));
        if cfg!(windows) {
            assert!(text.contains("O''Brien $words.txt"));
        } else {
            assert!(text.contains("O'\"'\"'Brien $words.txt"));
        }
        assert!(!text.contains("one.txt"));
        assert!(text.contains(if cfg!(windows) {
            "--resume-from $session"
        } else {
            "--resume-from \"$session\""
        }));
        assert!(text.contains("--backend opencl"));
        assert!(text.contains("--backend cpu --hashes"));
        assert!(text.contains("fixture-2-results.json"));
        assert!(!text.contains("Replace the $hashes placeholder"));
        assert!(guide.text(2).is_err());
    }

    #[test]
    fn unavailable_files_give_preparation_steps_without_invented_recovery_paths() {
        let mut guide = guide();
        guide.files.clear();
        let text = guide.text(0).unwrap();
        assert!(text.contains("Unpack to ready/"));
        assert!(!text.contains("& $gpu recover"));
        assert!(guide.text(1).is_err());
    }

    #[test]
    fn missing_executable_and_capture_placeholder_are_explicit() {
        let mut guide = guide();
        guide.executable_found = false;
        guide.hashes_placeholder = true;
        let text = guide.text(0).unwrap();
        assert!(text.contains("was not found"));
        assert!(text.contains("Replace the $hashes placeholder"));
    }

    #[test]
    fn executable_discovery_uses_sibling_projects_and_release_bundle_ancestors() {
        let tmp = tempfile::tempdir().unwrap();
        let expected = tmp.path().join(if cfg!(windows) {
            "wifi-gpu-public/build/wifi-gpu.exe"
        } else {
            "wifi-gpu-public/build/wifi-gpu"
        });
        std::fs::create_dir_all(expected.parent().unwrap()).unwrap();
        std::fs::write(&expected, b"not executed").unwrap();
        let config = tmp.path().join("wifi-wordlists/catalog.toml");
        let app = tmp
            .path()
            .join("wifi-wordlists/target/release/wifi-wordlists.exe");
        assert_eq!(discover(&config, &app), expected);
        assert_eq!(
            discover(&tmp.path().join("custom/config/catalog.toml"), &app),
            expected
        );
        std::fs::remove_file(&expected).unwrap();
        assert_eq!(discover(&config, &app), expected);
    }

    #[test]
    fn command_paths_handle_windows_prefixes_and_reject_control_characters() {
        assert_eq!(
            path_text(Path::new(r"\\?\C:\words\test.txt")).unwrap(),
            r"C:\words\test.txt"
        );
        assert_eq!(
            path_text(Path::new(r"\\?\UNC\server\share\words.txt")).unwrap(),
            r"\\server\share\words.txt"
        );
        assert!(quote("bad\npath").is_err());
        assert!(quote("bad\0path").is_err());
        assert_eq!(quote("$x`$(test);'end").unwrap(), "'$x`$(test);''end'");
    }

    #[test]
    #[cfg(windows)]
    fn powershell_parses_escaped_paths_as_single_literal_values() {
        let tmp = tempfile::tempdir().unwrap();
        let values = [
            "C:\\O'Brien\\$words`$(not_a_command).txt",
            "C:\\left‘right’low‚high‛\\žodžiai.txt",
        ];
        let records: Vec<_> = values
            .iter()
            .map(|value| serde_json::json!({"value":value,"quoted":quote(value).unwrap()}))
            .collect();
        let data = tmp.path().join("data.json");
        std::fs::write(&data, serde_json::to_vec(&records).unwrap()).unwrap();
        let script = tmp.path().join("parse.ps1");
        std::fs::write(&script, r#"param($DataPath)
$ErrorActionPreference = 'Stop'
$records = Get-Content -LiteralPath $DataPath -Raw -Encoding UTF8 | ConvertFrom-Json
foreach ($record in $records) {
    $tokens = $null; $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseInput($record.quoted, [ref]$tokens, [ref]$parseErrors)
    if ($parseErrors.Count -ne 0 -or $ast.EndBlock.Statements.Count -ne 1) { throw 'Invalid literal' }
    $expression = $ast.EndBlock.Statements[0].PipelineElements[0].Expression
    if ($expression -isnot [System.Management.Automation.Language.StringConstantExpressionAst] -or $expression.Value -cne $record.value) { throw 'Literal changed' }
}
"#).unwrap();
        let output = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(script)
            .arg(data)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
