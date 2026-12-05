# Explicit dictionary preparation

`prepare --id libreoffice-lt` reads the previously downloaded paired sources.
`prepare --file words.txt --license TEXT` processes a UTF-8 line-oriented list.
Adding `--affix dictionary.aff` treats the input as a Hunspell `.dic` file. No source
download occurs implicitly during preparation. Both `--case` and
`--transliteration` are required and recorded in the manifest.

The supported Hunspell subset is declared UTF-8, single ASCII flags, ordinary
prefix/suffix rules and their cross products. TRY, MAP and REP affect spelling
suggestions, not generated word forms. Unsupported directives, continuation flags,
encodings, dictionary syntax or unknown flags fail explicitly. This is not a
general compound-word generator or a claim of full Hunspell compatibility.

Expansion uses pinned zspell 0.5.5 with the documented `wifi2` adapter. Affix rules
are compiled once, then evaluated incrementally for each source entry. The prefix/
suffix cross product is never collected in RAM. Each entry's raw forms are deduplicated
and sorted lexically in a temporary SQLite database; separate entries with the same
stem retain their original positions. Global deduplication preserves the first
output occurrence. Both SQLite databases use an 8 MiB page cache each.
Suggestion-only tables are excluded after validation. A strip must match and leave
a nonempty stem; `FULLSTRIP` and continuation flags are unsupported.

Per-entry staging has explicit implementation limits: 1,000,000 distinct raw forms,
64 MiB of raw word bytes, and 5,000,000 rule evaluations. Exceeding any limit fails
the operation without registering partial output. These limits are separate from
`--max-output-bytes`, which applies to the transformed, deduplicated output.
Cancellation is checked before every rule evaluation and staging insertion.
Generated digit suffix/prefix combinations are outside preparation.

Manifests record `preparation_version: 3`, enumeration
`source-entry-then-lexical-form-v2` and expander `zspell-0.5.5+wifi2`. The corrected
semantics create new version IDs; previously registered versions are not modified.

The pipeline is expansion, NFC normalization, selected casing in argument order,
then transliteration, optional combined substitutions, filtering and deduplication.
Case choices can be comma-separated or repeated and must be unique.
`capitalize` uppercases the first character
and lowercases the remainder. `both` emits the requested Unicode form before its
ASCII counterpart. Lithuanian mappings are ą/a, č/c, ę/e, ė/e, į/i, š/s, ų/u, ū/u,
ž/z, preserving case. Other non-ASCII characters cause that ASCII variant to be
counted as unmapped and skipped; `both` retains the Unicode variant.

## Optional substitutions

`--leet` keeps each prepared word and adds one combined variant using
`a/A=4`, `e/E=3`, `i/I=1`, `o/O=0`, `s/S=5`, `t/T=7`.
For example, `pomidoras` also produces `p0m1d0r45`. Casing and requested
transliteration happen first; every occurrence of the selected letters is replaced.
Subsets of mappings and individual-character combinations are not generated.

Alternatively, repeat `--substitute 'o=0' --substitute 'a=4'` for explicit,
case-sensitive mappings; this produces `pomidoras` and `p0mid0r4s`. Each mapping
is exactly three ASCII bytes: a letter, `=`, and one printable ASCII character
(including space). Quote punctuation/space targets, e.g. `--substitute 's=$'`
or `--substitute 'a= '`. `o=0` leaves `O` unchanged; specify `O=0` separately.
Duplicate source letters, identity mappings, malformed entries and more than
52 mappings fail. `--leet` and `--substitute` cannot be combined.

All substitutions inspect the original word, so `a=b` and `b=8` turn `ab` into
`b8`, without cascading. Originals are emitted before changed variants and the
existing global deduplication retains the first occurrence. Unique output grows
by at most a factor of two for the same selected case/transliteration options;
scratch storage and registration copies require additional disk space.

The manifest records the sorted resolved `options.substitutions`, including
the expansion of `--leet`. Equivalent custom mappings and the preset have the
same immutable ID. Empty substitutions are omitted, preserving existing output,
provenance and IDs. Preparation version 3 and library schema 2 remain unchanged.
Existing `--preview`, output bounds and cancellation apply to the added variants.

```powershell
& $words prepare --id libreoffice-lt --case original,capitalize --transliteration both --leet --json
```

## Word lengths

Short words are retained. `--max-word-bytes` is an optional positive UTF-8 byte limit
on transformed words (zero is invalid; omission means no word-length cap);
it is not a combined password limit. The default output cap is 256 GiB and can be
set explicitly with `--max-output-bytes`. UTF-16 and malformed UTF-8 are rejected.
NUL/embedded line separators are rejected rather than silently removed. Only one
LF and one preceding CR are removed at each line ending; additional CRs are invalid.

`--preview` performs the full preparation to temporary disk, reports exact counts,
bytes, duplicate/skip counts and samples, then removes temporary output. It does
not register a version. Ordinary preparation registers the result and returns its
ID, path and statistics. Optional explicit exports require both `--output` and
`--manifest`. Export destinations must be distinct files outside managed storage,
including after resolving parent-directory aliases and Windows case aliases.
Both files are staged with cancellation checks before either is published. A
cancelled copy preserves existing exports. Each publication uses an atomic rename;
the two renames are not a filesystem transaction. Once publication starts, it finishes
the pair unless a filesystem error occurs. Registration remains available if an
export fails or is cancelled after registration.

Source: https://github.com/LibreOffice/dictionaries/tree/8c45ec68d6b0346467c7ee23a6901139d129e468/lt_LT

| File | SHA-256 |
| --- | --- |
| lt.dic | `a751750b040623cf408cf1a3b6f6336141b55ac9519e54068dbeaa52eb395ccd` |
| lt.aff | `79c6f8304490d1c8b27ec93e509b2f635d9bb21d45a2d41c15162b18c8ff897c` |
| COPYING | `c5c73b4e3743ed2b959c70e886c4acee20d8654002ccdabac0a51af977ee2a17` |

The sources contain 85,792 declared entries; `.dic` is 1,181,184 bytes and `.aff`
99,714 bytes. These counts describe the source, not the expanded/variant output.

## Measured full output

The initial `wifi1` snapshot measured on 2026-12-01 with
`--case original,lower,capitalize,upper --transliteration both` produced
**173,737,254 unique entries / 2,988,015,094 bytes** (2.99 GB, about 2.78 GiB).
Full affix expansion is much larger than the source dictionary. Its SHA-256 is
`b351ef39efc58f08b33cafd007b6292319897127e664504f6999518524f5139a`.
These are historical results from preparation version 2. They are not the checksum,
ordering or exact counts of the corrected version 3 generator. See
[validation evidence](validation.md). This generated list is not bundled in Git.

## Use through recovery v2

Preparation progress reports completed dictionary entries as a percentage and
expanded forms separately. Entry costs vary; this is not a time estimate or a
count of unique output words. Casing, transliteration and substitutions are
included in each entry's completion. Saving has its own byte percentage;
post-generation checks and publication are labelled as finalization. Only the
completed task confirms success. The final manifest provides unique words and size.

The helper's schema-2 JSON progress includes optional `entries: {done,total}` during
dictionary generation, alongside unchanged form counters. Plain lists have no
entry percentage. `--json --progress-json` writes progress to stderr and the result
to stdout; `--json` alone suppresses progress. Local Ctrl+C cancels preparation.
Client watch Ctrl+C only detaches. Use client `--details` for mappings and full
operation options, or `--json` for complete snapshots. A quieter long watch is
`wifi-recovery-client --poll-interval 30 wordlists task --watch`; completion
detection is correspondingly delayed. The default polling interval is 2 seconds.

The recovery API invokes this same executable and catalog. `wifi-recovery-client wordlists prepare --catalog-id libreoffice-lt --case original,capitalize --transliteration both` starts preparation while recovery is idle; `wordlists task --watch` displays its result. The returned immutable ID is used by `submit --mode append --wordlist-id ID --mask '?d?d?d?d' --increment --increment-min 0 --increment-max 4`.

The API owns `data-dir/wordlists`. For custom local imports stop the API and its workers before using the standalone helper there. Completed job references prevent deletion until those jobs are deleted. Only one library mutation runs at a time; no concurrent-import feature or wordlist upload is added. Library publication/reference changes use durable rename barriers. After interruption, completed versions and resumable downloads survive; the next locked open removes unpublished preparation/import/extraction staging.
