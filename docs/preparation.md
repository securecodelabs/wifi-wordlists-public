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

Expansion uses pinned zspell 0.5.5 in batches of 8 source entries, ordered by
source entry and then lexical expanded form. Suggestion-only tables are excluded from the generation parser after validation. Each
batch loads only its referenced affix groups; continuation flags are unsupported.
The batch limit bounds expansion
memory; no full expanded dictionary is kept in RAM. Global deduplication uses a
temporary SQLite table with an 8 MiB page cache and preserves the first output
occurrence. Duplicate raw forms inside an expansion batch are coalesced by the
expander. Generated digit combinations are outside preparation.

The pipeline is expansion, NFC normalization, selected casing in argument order,
then transliteration and deduplication. `capitalize` uppercases the first character
and lowercases the remainder. `both` emits the requested Unicode form before its
ASCII counterpart. Lithuanian mappings are ą/a, č/c, ę/e, ė/e, į/i, š/s, ų/u, ū/u,
ž/z, preserving case. Other non-ASCII characters cause that ASCII variant to be
counted as unmapped and skipped; `both` retains the Unicode variant.

Short words are retained. `--max-word-bytes` is an optional base-word byte limit;
it is not a combined password limit. The default output cap is 256 GiB and can be
set explicitly with `--max-output-bytes`. UTF-16 and malformed UTF-8 are rejected.
NUL/embedded line separators are rejected rather than silently removed.

`--preview` performs the full preparation to temporary disk, reports exact counts,
bytes, duplicate/skip counts and samples, then removes temporary output. It does
not register a version. Ordinary preparation registers the result and returns its
ID, path and statistics. Optional explicit exports require both `--output` and
`--manifest`. Registration remains available if a subsequent export fails.

Source: https://github.com/LibreOffice/dictionaries/tree/8c45ec68d6b0346467c7ee23a6901139d129e468/lt_LT

| File | SHA-256 |
| --- | --- |
| lt.dic | `a751750b040623cf408cf1a3b6f6336141b55ac9519e54068dbeaa52eb395ccd` |
| lt.aff | `79c6f8304490d1c8b27ec93e509b2f635d9bb21d45a2d41c15162b18c8ff897c` |
| COPYING | `c5c73b4e3743ed2b959c70e886c4acee20d8654002ccdabac0a51af977ee2a17` |

The sources contain 85,792 declared entries; `.dic` is 1,181,184 bytes and `.aff`
99,714 bytes. These counts describe the source, not the expanded/variant output.

## Measured full output

On 2026-12-01, the pinned source with
`--case original,lower,capitalize,upper --transliteration both` produced
**173,737,254 unique entries / 2,988,015,094 bytes** (2.99 GB, about 2.78 GiB).
Full affix expansion is much larger than the source dictionary. Its SHA-256 is
`b351ef39efc58f08b33cafd007b6292319897127e664504f6999518524f5139a`.
See [validation evidence](validation.md). This generated list is not bundled in Git.
