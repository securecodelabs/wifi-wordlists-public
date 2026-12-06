# wifi-wordlists

Version **0.10.2**. See the [matched v2 releases, examples and upgrade procedure](docs/v2-release.md).

Version **0.10.2** prevents concurrent exports from mixing words and manifests,
including exports from separate library directories. Contending commands fail
with `Output is busy`; retry after the current writer finishes.

A Windows and Linux wordlist manager with a terminal menu and a scriptable CLI.
Download catalog sources with resume, verify and unpack archives, prepare explicit
Lithuanian spelling variants, and register reusable wordlist versions with counts,
SHA-256 identities and sparse seek indexes. Use data you have permission to process.

This public repository starts from a reviewed source snapshot with fresh history.
It contains no downloaded password collections, private captures or operational data.
Original code is [Apache-2.0](LICENSE); dictionaries and dependencies retain their
own licenses. See [third-party notices](THIRD_PARTY_NOTICES.md).

Linux 0.8.1 fixes an unguarded AVX instruction in the 0.8.0 release build.
Use 0.8.1 on hosts with a restricted CPU feature set, including virtual machines.
The release build pins Rust and native C code to baseline x86-64 and tests
preparation under an emulated CPU without AVX before publishing.

## Build and test

Install Rust 1.93.0 or newer. Windows needs the MSVC C++ build tools; Linux needs
a C compiler, pkg-config and OpenSSL development headers. SQLite is compiled from
the locked bundled dependency; no database service is needed.

```powershell
cargo +1.93.0 build --release --locked
cargo +1.93.0 test --locked --all-targets
cargo +1.93.0 fmt --all -- --check
cargo +1.93.0 clippy --locked --all-targets -- -D warnings
```

On Linux, use the same commands and `./target/release/wifi-wordlists` as the executable.
On Windows, prefer `wslc` for isolated Linux validation; use native tools for Windows.
See [contributing](CONTRIBUTING.md) for all local checks.

Releases include Windows/Linux archives with documentation and provenance. The
same Linux executable and `catalog.toml` are also published separately with
SHA-256 checksums for the deployment role; direct installs must supply both.

Version 0.10.1 fixes missing download/unpack counters in API client reports.
All schema-2 progress uses `done`, `total`, and `unit`; byte-specific counter
aliases are removed. Rate, timing, file and resume metadata are retained.

## Lithuanian wordlists

Run from this repository directory. Downloads and preparation are separate explicit
steps. Neither preparation nor importing a list launches password recovery.

```powershell
$words = '.\target\release\wifi-wordlists.exe'
& $words download --id libreoffice-lt
& $words prepare --id libreoffice-lt --case original,lower,capitalize,upper --transliteration both --json
```

Preparation returns an immutable ID, managed text-file path, manifest and statistics.
Use `--preview` to compute exact counts and samples without registering a version.
Optional `--output lt-variants.txt --manifest lt-variants.json` exports both files.
Existing exports require explicit `--overwrite`.
Concurrent exports to either destination fail with `Output is busy`, including exports from separate library directories. Both destinations stay locked through publication. Small `.wifi-output-locks` directories remain beside exports; leave them in place while commands may run. Locks release automatically on process exit or a crash. The two-file publication is still subject to I/O errors or power loss; check the command's exit status.

The paired LibreOffice `.dic` and `.aff` files and license are pinned and verified.
Preparation expands supported affixes, normalizes NFC, applies selected casing,
transliterates only when requested, and deduplicates in stable order. Short words
remain; the recovery engine decides whether a word combined with a mask is valid.
Digit suffixes/prefixes are generated during recovery, never stored as millions of variants.
See [preparation semantics and provenance](docs/preparation.md).

Preparation also accepts `--leet` to retain originals plus one combined
leetspeak variant, or repeated `--substitute 'o=0'` mappings. These options are
mutually exclusive; the exact resolved mappings are recorded in the manifest.

The initial Lithuanian expansion with all four case choices and both spellings
measured **173.7 million entries / 2.99 GB**. This is the historical preparation-v2
baseline; the corrected v3 generator uses new ordering/provenance and needs a new
full measurement. Generated lists are local and excluded from this repository.
See [validation](docs/validation.md).

## Reusable library

```powershell
& $words library import --file .\custom.txt --license 'My own test data' --json
& $words library list --json
& $words library info --id $wordlistId --json
& $words library sample --id $wordlistId --offset 4096 --count 10 --json
& $words library verify --id $wordlistId --json
& $words library retain --id $wordlistId --reference job-example
& $words library release --id $wordlistId --reference job-example
& $words library delete --id $wordlistId --yes
```

Import copies a file once. Repeating the same import and provenance reuses the same
version. Recovery jobs can share its managed path without copying it. References
prevent deletion until explicitly released. The wordlist ID is distinct from a
catalog ID such as `rockyou-original`.

Large catalog downloads run on whichever computer hosts this executable. They use
bounded streaming, resumable downloads and extraction limits. Original RockYou is
about 140 MB extracted; RockYou2024 is about 156 GB. Neither is downloaded by tests.
Allow space for archives, extracted data, preparation and registration staging.

The v2 recovery API invokes this helper for server-side library operations and
retains immutable versions for jobs. The engine consumes their sparse indexes.
The client provides remote library commands; there are no wordlist uploads.
This executable provides local operations and JSON; it does not start an HTTP service.

## Other operations

Run without a command for the terminal menu, or use `list`, `info --id ID`,
`download --id ID`, `unpack --id ID`, `verify --id ID`, `paths --id ID --ready-files`,
`count-candidates --id ID`, or `COMMAND --help`. Use `--config FILE` and
`--storage-dir DIRECTORY` explicitly to choose configuration/storage.

The public CLI uses canonical subcommands and named selectors. Legacy `--download`
command aliases, positional IDs, `--unpack` aliases and v1 catalog/storage markers
are rejected. JSON output uses schema version 2. See [CLI contract](docs/cli.md)
and [library format](docs/library.md). New library/preparation operations are CLI
operations; the existing terminal menu continues to manage catalog archives.
