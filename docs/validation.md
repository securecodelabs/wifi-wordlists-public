# Wordlists public snapshot validation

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

## Complete Lithuanian preparation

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

## Integration boundary

HTTP resumable uploads, remote library operations, job references and GPU use of the
sparse index remain planned work in the recovery API/client/engine projects. The
local tool is implemented; this validation does not claim that the deployed service
already accepts v2 wordlist IDs or new recovery options. Public repository creation
and source pushes do not publish binaries or a version tag.
