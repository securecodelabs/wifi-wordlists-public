# Third-party notices

Original project code is Apache-2.0. This license does not relicense dictionaries,
downloaded password collections or dependencies.

| Material | Origin | License |
| --- | --- | --- |
| Lithuanian spelling dictionary metadata and retained license | LibreOffice dictionaries, revision `8c45ec68d6b0346467c7ee23a6901139d129e468`, `lt_LT/`; ispell-lt 1.3.2 | BSD-3-Clause; [full notice](third_party/ispell-lt/COPYING) |
| Hunspell parser/expander | `zspell` 0.5.5, https://github.com/pluots/zspell | Apache-2.0; [upstream notice](third_party/zspell/LICENSE) and [local changes](third_party/zspell/PROVENANCE.md) |
| Unicode normalization | `unicode-normalization`, pinned in Cargo.lock | MIT OR Apache-2.0 |
| Disk-backed deduplication | `rusqlite` / bundled SQLite, pinned in Cargo.lock | rusqlite MIT; SQLite public domain |

The Lithuanian `.dic` and `.aff` files are downloaded on explicit request, not
bundled in source. Preparation manifests retain their revision, checksums and full
dictionary license. Preserve that manifest/license when distributing derived lists.
All repository test dictionaries are synthetic project fixtures unless identified
otherwise. No RockYou data is bundled. Catalog entries document their individual
sources and license descriptions; a download URL is not a blanket redistribution grant.

Cargo.lock pins the complete dependency graph. Binary archives include the generated
[crate license bundle](third_party/rust/CRATE_LICENSES.txt), in addition to this
document and the project license. Regenerate it with
`cargo fetch --locked` and `python scripts/dependency-licenses.py` after dependency
updates; CI checks that the bundle matches the lockfile.
