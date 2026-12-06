# CLI reference

Run `wifi-wordlists.exe` without an action for the interactive menu. Only canonical subcommands are accepted; legacy command aliases are rejected. Use one action per invocation. `--unpack-after` explicitly chains extraction after download/import.

The menu requires terminal input and output. Redirected menu invocations, unknown entry IDs and unsupported menu/preview options fail before storage is created or locked. Use explicit CLI actions in scripts; `preview` works without a terminal.

```powershell
.\wifi-wordlists.exe --help
.\wifi-wordlists.exe download --help
.\wifi-wordlists.exe delete --help
```

## Global options

Global options work before or after an action.

Catalogs must be regular UTF-8 files no larger than 1 MiB. Every catalog entry
requires a nonblank license/provenance label; use an explicit value such as
`Unknown` when the source does not supply a license.

| Option | Meaning |
| --- | --- |
| `--config PATH` | Load a TOML catalog. Default search order: `catalog.toml` beside the executable, `../share/wifi-wordlists/catalog.toml` in a release bundle, then the current directory. An explicit path overrides discovery. |
| `--storage-dir PATH` | Override storage for this invocation without editing TOML. A relative override is resolved against the current directory; the catalog's own relative `storage_dir` is resolved against the catalog location. |
| `--json` | One JSON result on stdout; no progress output. Not available for TUI or text preview. |
| `--quiet` | Suppress progress on stderr; preserve final output and errors. |
| `--help` / `-h` | Usage and options. With an action, show its specific help. |
| `--version` / `-V` | Executable version. |

## Actions

`ID` is the catalog's stable ID, shown by `list`. A single-entry action accepts `--id ID` only.

| Action | Options / arguments | Result |
| --- | --- | --- |
| `tui` | Global catalog/storage options | Open the arrow-key console menu. |
| `check` | Global options | Validate the catalog without creating the library or making network requests. |
| `list` | `--search TEXT`, `--state STATE` | Show matching entries and local states. Search matches ID, name or category, case-insensitively. State is `ready`, `downloaded`, `partial`, `missing` or `manual`. Filters combine. |
| `info` | `--id ID` | Show source URL, format, integrity information and local paths. JSON includes the complete catalog entry and saved receipt. |
| `paths` | `--id ID`, optional `--ready-files` | Show managed paths. `--ready-files` recursively lists existing ready files, sorted, one absolute path per line; with JSON, use the `files` array. An absent ready directory gives an empty list. |
| `wifi-gpu` | `--id ID`, `--file-index N`, `--hashes PATH`, `--executable PATH` | Print a PowerShell usage guide for the highlighted wordlist's actual ready file. File index is one-based, defaults to 1, and follows the same sorted order as `paths --ready-files`. Does not launch recovery. |
| `download` | Selection, batch options, `--unpack-after`, `--skip-existing` | Download or resume each selected archive, verify configured checksums and optionally unpack it. |
| `unpack` | Selection, batch options, `--skip-existing` | Unpack each selected archive. |
| `verify` | Selection and batch options | Verify archive contents against publisher checksums and recorded local fingerprints. |
| `import` | `--id ID --file PATH`; optional `--unpack-after`, `--dry-run` | Copy a local file into its catalog entry, check integrity and optionally unpack. Original stays untouched. |
| `delete` | `--id ID[,ID...]` or `--all`; `--kind archive\|ready\|all`; `--yes`; batch options | Remove the selected kind of managed data. `--yes` is required for actual deletion; a dry run needs no confirmation. Positional selectors are rejected. |
| `config-show` | Global options | Print the effective catalog as TOML, or as the `catalog` object with JSON. Does not create storage. |
| `config-init` | `--output PATH` | Write the shipped default catalog to a new file. Parent directory must exist. Existing files are never overwritten. Does not require an existing catalog. |
| `config-edit` | `--config PATH` if needed | Open the catalog in the system editor. Other CLI invocations reload it automatically. |
| `open` | `--id ID`, optional `--source` | Open the local folder in Explorer, or open the publisher page with `--source`. |
| `preview` | `--width 40..240`, `--height 10..100` | Render a static text preview. Defaults to 120 x 40. |

Deletion kinds: `archive` removes the archive, interrupted download and receipt while retaining ready files; `ready` removes unpacked files while retaining the archive; `all` removes the entire managed entry, including abandoned extraction staging directories.

Deleting an absent entry succeeds without creating its directory. Verify/Unpack on a missing entry fails without creating entry metadata. Invalid saved receipts are reported as errors; verification never silently replaces a malformed integrity record. A failed download checksum invalidates resume metadata so the next Download fetches a fresh copy. Cancellation keeps resume metadata for a later attempt. The `--storage-dir` override also persists through catalog reloads in the interactive menu.

Library state queries reject empty completed archives, directories in place of archive/partial files, and a regular file in place of `ready/`. `paths --ready-files` likewise requires an extracted directory. Explicit deletion can still remove damaged data within an owned entry.

If a list/info query fails while reading saved state, the error identifies the affected catalog entry. JSON returns `ok: false` and the error chain; it does not silently omit damaged entries.

## Selection and batches

Download, unpack and verify accept one selection form:

```powershell
.\wifi-wordlists.exe verify --id probable-wpa-top204k,rockyou-original
.\wifi-wordlists.exe verify --id probable-wpa-top204k --id rockyou-original
.\wifi-wordlists.exe verify --all
```

Do not mix `--id` and `--all`; positional IDs are rejected. Duplicate IDs run once, in first-requested order. All IDs must exist before any operation starts. `--all` uses catalog order. Explicit download of a manual-only source fails with import guidance; `download --all` records it as skipped. Unpack and verify with `--all` also try missing entries and report their errors.

| Batch option | Meaning |
| --- | --- |
| `--dry-run` | Plan operations without downloads, extraction, deletion or library creation. This is a plan, not a guarantee that the eventual network/file operation will succeed. |
| `--continue-on-error` | Continue with the next entry after failure; return exit code 1 if any entry failed. Without it, stop after the first failed entry. |
| `--skip-existing` | Download/unpack only: skip nonempty archive files/ready directories without re-verifying their contents. Empty archives and wrong filesystem types are errors, also with `--dry-run`. Dictionary downloads always verify and reuse existing pinned inputs, completing missing affix/license files; their dry runs report `planned`. It does not overwrite existing data or skip other errors. |
| `--unpack-after` | Download/import only: unpack only after success. With download `--skip-existing`, an existing archive can still be unpacked if its ready directory is absent. |

No operation overwrites an existing completed archive or ready directory. Delete explicitly first to replace it. Resumable `.partial` files are managed internally: repeat the download command to resume when the server supports it.

For plain text, `unpack` checks free space using the verified archive length, regardless of a missing or oversized catalog estimate. `max_unpacked_bytes` remains enforced. With `--unpack-after`, a failed download prevents that entry's unpack step; a failed unpack preserves its archive and integrity receipt. `--continue-on-error` proceeds to the next entry, but the batch still exits 1.

Resume requires a quoted strong ETag, or (only when no ETag is supplied) Last-Modified with a valid response Date at least 60 seconds later. This is the application's conservative clock margin for date-based validation. Weak/malformed validators and older date-based resume metadata without a saved Date cause a full restart; older strong-ETag metadata remains compatible. A server may introduce a strong ETag during a valid date-based resume; later attempts use that ETag. An explicitly changed original validator is rejected before new bytes are appended.

```powershell
# Preview a whole-catalog operation first.
.\wifi-wordlists.exe download --all --unpack-after --dry-run --json

# Selected downloads, sequentially, keeping completed existing files.
.\wifi-wordlists.exe download --id probable-wpa-top204k,rockyou-original --unpack-after --skip-existing --continue-on-error

# Use another disk without editing the catalog.
.\wifi-wordlists.exe --storage-dir 'D:\Wordlists' download --id probable-wpa-top204k --unpack-after

# Preview and then remove only archives; keep unpacked files.
.\wifi-wordlists.exe delete --all --kind archive --dry-run
.\wifi-wordlists.exe delete --all --kind archive --yes
```

## Output, cancellation and exit codes

Plain CLI results go to stdout; progress goes to stderr. `--quiet` only suppresses progress. `--json` emits exactly one JSON document, including operation failures. Parser errors such as unknown options still use the standard help/error text on stderr and exit 2.

JSON objects include `schema_version: 2` and `ok`. Batch reports include `selected`, `processed`, `cancelled`, `dry_run`, and per-step `results`. Each result includes `id`, `action`, `status` and `message`; deletion results also include `kind`. Status is `planned`, `skipped`, `ok`, `error` or `cancelled`. `processed` counts entries visited, not successful entries. Fail-fast/cancelled batches may have fewer results than selected entries.

| Exit code | Meaning |
| --- | --- |
| 0 | Action succeeded, or all selected steps completed/planned/skipped successfully. |
| 1 | Configuration, selection or operation failed; includes partial batch failure. |
| 2 | Invalid command-line syntax/options. |
| 130 | Ctrl+C cancellation during batch/import work. |

Ctrl+C cancels the active job and stops subsequent jobs. The process waits for the worker to finish cleanup before releasing the library lock. Cancellation is checked every 100 ms while awaiting HTTP response headers, redirects or body data; synchronous filesystem work and cleanup can take longer. A completed filesystem commit may finish before cancellation is observed. Download partials are retained for resume, incomplete extraction staging is removed, and completed files remain. There is no detached CLI daemon: closing the process does not leave queued work running.

The TUI and CLI share an exclusive library lock. Close the TUI before operating on the same library from a CLI process. `check`, `config-show`, `config-init` and dry-run planning do not acquire that library lock.

## Use ready files with wifi-gpu

The **Use with wifi-gpu...** action in the console menu and `wifi-gpu` CLI use the same guide generator. For copyable commands:

```powershell
.\wifi-wordlists.exe wifi-gpu --id probable-wpa-top204k --hashes 'C:\captures\network.hc22000'
.\wifi-wordlists.exe wifi-gpu --id rockyou-original --file-index 2 --json
.\wifi-wordlists.exe wifi-gpu --id probable-wpa-top204k --executable 'D:\Tools\wifi-gpu\wifi-gpu.exe'
```

`--hashes` and `--executable` accept paths relative to the current directory. Without `--hashes`, the guide explicitly asks you to replace a placeholder. Executable discovery checks the sibling `wifi-gpu-public/build/wifi-gpu.exe` next to the selected catalog's project and the running app's project; `--executable` overrides it. Keep the executable's `kernels` directory beside it. Missing executables are reported in the guide, and missing ready files produce preparation instructions without a recovery command. Invalid file indices fail. No downloads or recovery jobs are started by this action.

JSON contains `guide` (ID/name, executable path and availability, capture path/placeholder flag, sorted `files`), the selected one-based `file_index`, and complete guide `text`. New runs use per-entry/per-file result and session names in the PowerShell working directory. Choose fresh output names for another capture. Resume keeps the original inputs and output path. The guide provides Vulkan, OpenCL and CPU options and explains recovery exit codes.

The manager exposes file paths; it does not launch recovery automatically. For an entry that produces one ready file:

```powershell
$result = .\wifi-wordlists.exe paths --id probable-wpa-top204k --ready-files --json | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $result.files.Count -ne 1) { throw 'Select one ready wordlist file first' }
& ..\wifi-gpu-public\build\wifi-gpu.exe recover --mode wordlist --hashes '.\capture.hc22000' --wordlist $result.files[0]
```

Multi-file archives return all ready files. Choose the intended text wordlist; archive contents are preserved without automatic filtering or deduplication.

## Immutable library and preparation

See [preparation](preparation.md) for `prepare` and [library](library.md) for
`library import|list|info|verify|sample|retain|release|delete`. These use schema 2.
Use `--json --progress-json` for progress on stderr and one final result on stdout.
All schema-2 progress uses `phase`, `done`, `total`, and `unit`: `forms` for
dictionary expansion and `bytes` for catalog download/extraction and other byte
phases. Counters are numbers; an unknown `total` is `null`. Catalog events also
retain rate, timing, file and resume metadata; `total_estimated` identifies an
estimated extraction total. Byte phases use `done`/`total`, without
`bytes_done`/`bytes_total` aliases.
There is no environment variable that silently enables progress output.

Catalog schema and ownership markers use version 2. Use fresh storage with this
public tool; old markers are rejected rather than migrated. Local helper operations
are synchronous and serialize through the library lock. Durable remote operation
IDs and recovery submission by wordlist ID are provided by the matched v2
API/client. There are no HTTP wordlist uploads. See [v2 integration](v2-release.md).
