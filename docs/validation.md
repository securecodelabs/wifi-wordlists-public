# Wordlists public snapshot validation

## v0.8.1: released-binary CPU compatibility

Post-release testing on a virtual CPU without AVX reproduced a SIGILL during
preparation. The same 0.8.0 Linux artifact fails the new QEMU Nehalem regression.
The fix pins Rust and bundled native C code to baseline x86-64; CI and the exact
release build must pass that preparation test before publication.
The emulated check uses pinned Ubuntu userspace so an optimized library from the
build runner cannot require instructions absent from the emulated CPU. Local
validation uses the same no-AVX test in `wslc` and on the actual target host.

## v0.8.0: v2 integration

On 2026-12-03, 153 Windows and 154 Linux Rust tests passed, including durable
publication/cleanup and server-helper integration. The matched six-executable
acceptance suite covered Lithuanian preparation, retained versions and actual
CPU/HIP recovery. See [v2 validation and release set](v2-release.md).

The reports below describe earlier releases, not the current integration boundary.

## v0.7.3: repeated three-pass review

Reviewed locally on 2026-12-01 in three sequential passes:

1. CLI and release portability: generated GPU-guide commands used a removed alias;
   released binaries also failed to discover `share/wifi-wordlists/catalog.toml`
   when launched from another directory. Both paths now have regression coverage.
2. Catalog input and provenance: a FIFO catalog blocked loading, file growth could
   bypass the initial size check, and blank catalog licenses bypassed custom-input
   validation. Catalog reads are now bounded and require a regular file; catalog
   entries require nonblank license/provenance labels.
3. Final fixes, storage safeguards, generated commands and packaging: checked the
   updated command through the actual CLI and exercised real archives on both
   platforms from unrelated working directories. Earlier release smoke checks ran
   from the repository directory, which masked the catalog-discovery defect.

Validation: 152 Rust tests on Windows and 153 on Linux in `wslc`, six Python
packaging tests, formatting, Clippy with warnings denied, optimized builds, static
security checks and clean secret scans. The locked dependency audit reported zero
vulnerabilities and no warnings. Both local archives passed file and checksum
verification, version checks and bundled-catalog discovery outside the repository.
Preparation remains version 3; word-generation semantics are unchanged.

## v0.7.2: three review passes

Reviewed locally on 2026-12-01 in three sequential passes:

1. Dictionary and CLI correctness: accept uppercase pinned checksums consistently,
   complete affix/license downloads with `--skip-existing`, and reserve `.sources`.
2. Storage and cancellation: reject special files before blocking opens, validate
   partial-download file types, bound manifest reads, and pass cancellation through
   sparse-index validation and sampling.
3. Final changes, provenance and packaging: reject blank custom licenses, include
   the README's contributing link target, and check the fixes and release contents.

Validation: 149 Rust tests on Windows and 150 on Linux in `wslc`, six Python
packaging tests, formatting, Clippy with warnings denied, and optimized builds.
Static security checks and redacted secret scans passed; the current locked
dependency audit reported zero vulnerabilities and no warnings. Linux regression
tests use real FIFOs with a timeout to detect blocked imports/preparation/metadata
reads and check that invalid partial files fail before network requests.

Two synthetic plain/dictionary fixtures produced identical manifests, immutable
IDs, statistics and bytes with the published v0.7.1 Windows binary and both new
platform binaries. A freshly prepared list recovered all 37 bundled `wifi-gpu`
synthetic records using its CPU backend. Preparation remains version 3; this release
does not change word-generation semantics or regenerate the complete Lithuanian list.

## Review fixes: preparation version 3

Validated locally on 2026-12-01 after fixing all eight review findings:

| Check | Evidence |
| --- | --- |
| Windows and Linux | 145 Rust tests on each platform; Clippy with warnings denied; optimized builds; Linux used Rust 1.93.0 inside `wslc` |
| Packaging | Six Python packaging tests passed |
| Security/lint | actionlint, zizmor, Ruff and Bandit passed; Git history and the uncommitted patch passed redacted secret scans |
| Export protection | Referenced content/metadata and new files under managed storage are refused; parent traversal, Windows case aliases and Linux parent symlinks are covered |
| References | Noncanonical names fail before mutation; releasing a case variant cannot release the canonical reference |
| Live export cancellation | SIGINT after 131,072 bytes of a 50,000,000-byte export returned 130, removed staging and published neither output file |
| Expansion bounds | A 1,024-by-1,024 prefix/suffix fixture fails at the raw staging limit without publishing; cancellation interrupts raw expansion and cleans both databases |
| Expansion memory probe | The 250-by-250 fixture with a one-byte final output cap used 12,660 KiB peak RSS, compared with 30,680 KiB in the original implementation; this is one measured fixture, not a process-wide memory guarantee |
| Dictionary correctness | All 31 representative Lithuanian cases still exactly match Hunspell, covering all 44 flags; synthetic tests cover mismatched/whole-stem stripping, repeated-stem ordering and embedded CR rejection |
| Existing engine integration | A freshly prepared v3 synthetic `labpass42` list recovered all 37 bundled engine fixtures using the CPU backend and the returned Windows path |

The new generator records `preparation_version: 3`, enumeration
`source-entry-then-lexical-form-v2` and expander `zspell-0.5.5+wifi2`. The complete
Lithuanian dictionary has **not** been regenerated with those corrected semantics.
The full-size figures and checksums below remain historical v2 evidence. No existing
registered version was rewritten. These local validation runs did not perform a
release or deployment; publication is tracked separately in GitHub Releases.

## Original publication baseline (`5deaf03`)

Validated locally on 2026-12-01. No GitHub release or production deployment is part
of this source publication. No large leaked-password list was downloaded for tests.

| Check | Evidence |
| --- | --- |
| Windows | 134 Rust tests; native release build; formatting and Clippy with warnings denied |
| Linux | 134 Rust tests; release build and Clippy using Rust 1.93.0 inside `wslc` |
| Packaging | Six Python packaging tests, including source metadata/checksum handling |
| Cancellation | Native Ctrl+C test returned 130, retained resumable download bytes and released the library lock |
| Dictionary reference | 31 representative entries covering all 44 flags used by the pinned Lithuanian source; exact generated sets matched Hunspell |
| Large preparation | Complete pinned dictionary prepared and registered; independent streaming SHA-256, byte count and newline count matched the manifest |
| Existing engine integration | Prepared synthetic `labpass42` variants recovered all 37 bundled `wifi-gpu` fixture records using the CPU backend; the returned Windows path was passed directly |
| Dependency audit | Zero vulnerabilities or informational warnings after updating bundled SQLite and URL parsing dependencies |
| Public source | Fresh history, selected source only, secret scan, no private history, caches, captures, downloaded lists or generated dictionaries |

The Hunspell reference was version 1.7.2 with upstream `wordforms` from commit
`779de72853501331cc2194b6efb3fb73dea1ffec`, SHA-256
`d88e043b709d8a201418f5c57c4d36e82fd3d45ee25cbabe4f9ee9b792d0e6c3`.
Reference commands used `LC_ALL=C.UTF-8` and GNU awk. Base words were included
explicitly alongside generated affixed forms. This is representative rule coverage,
not an exhaustive independent Hunspell comparison of every emitted form.

The application pins zspell 0.5.5 with a documented local patch for duplicate
cross-product metadata and zero-length affixes. See
[dependency provenance](../third_party/zspell/PROVENANCE.md). The application tests
include synthetic cross products, zero additions, unsupported directives, Unicode
normalization/transliteration, output limits, imports, index boundaries/corruption,
references, cancellation, canonical CLI rejection, exports and paired-source retries.

## Historical complete Lithuanian preparation (version 2)

Command options: `prepare --id libreoffice-lt --case original,lower,capitalize,upper
--transliteration both`, default 256 GiB output cap, no base-word length filter.

| Measure | Result |
| --- | --- |
| Dictionary revision | `8c45ec68d6b0346467c7ee23a6901139d129e468` |
| Source entries | 85,792 |
| Expander outputs before transformations | 36,599,443 |
| Unique prepared entries | 173,737,254 |
| Duplicate variant occurrences removed | 119,058,290 |
| Unmapped ASCII / too-long / empty skips | 0 / 0 / 0 |
| Prepared bytes | 2,988,015,094 |
| Prepared SHA-256 | `b351ef39efc58f08b33cafd007b6292319897127e664504f6999518524f5139a` |
| Immutable version ID | `6c9b93252f05149eeab78a19b00904113af5f91bd15d2d40faba016fe6ba3c65` |

These are base words, without any numeric mask expansion. Native/ASCII variants and
all four casing choices are explicit. The prepared file and its license-bearing
manifest remain local; they are excluded from the public source snapshot.

## Historical integration boundary at initial publication

HTTP resumable uploads, remote library operations, job references and GPU use of the
sparse index remain planned work in the recovery API/client/engine projects. The
local tool is implemented; this validation does not claim that the deployed service
already accepts v2 wordlist IDs or new recovery options. Public repository creation
and source pushes do not publish binaries or a version tag.
