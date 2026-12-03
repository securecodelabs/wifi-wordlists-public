# Immutable local library contract

The CLI operates under the exclusive lock for `--storage-dir`. Long-running work
is cancellable with Ctrl+C (exit 130). A caller should serialize operations; a
second writer fails clearly instead of racing. The HTTP API is responsible for
durable operation IDs, scheduling, resumable HTTP chunks and recovery-job references.

`library import --file PATH --license TEXT [--source TEXT] [--format text|hex]`
copies the input once into managed storage. Default format is text, source label
is `local-file`, and the default `--max-bytes` limit is 256 GiB. Input bytes are
preserved. Lines are bounded to 1 MiB; text may contain non-UTF-8 bytes. Hex input
must contain even-length hexadecimal lines. No candidate-length filtering occurs.
Inputs and manifests must be regular files; pipes and devices are rejected before
opening them. `library sample` observes cancellation while validating its sparse
index and reading lines.

Versions live at `versions/ID/` with `words.txt`, `manifest.json`, `index.bin` and
an optional `references/` directory. IDs hash the canonical manifest with an empty
ID field. It includes the output hash, interpretation, provenance/preparation
options, counts and index hash, so changed semantics create another version. No
absolute source path participates in version identity. A repeated import with the
same content and provenance verifies and reuses the existing version.

The schema-2 manifest contains a SHA-256, byte/physical-line counts, histogram of
decoded word lengths 0–63, oversized count, format, provenance, index stride and
index hash. Counts strip LF and a preceding CR, and ignore an initial UTF-8 BOM in text mode;
imports preserve these bytes. UTF-16 BOMs are rejected.
Empty physical lines count in histogram slot zero. They are not valid WPA words.
Text UTF-8 byte lengths can differ from character counts.

The sparse index is a sequence of little-endian u64 byte offsets, one at the
beginning of physical lines 0, 4096, 8192, etc. It is not a GPU candidate index.
File size is `ceil(lines / 4096) * 8`. A seek reads the relevant offset and skips
at most 4095 lines. `library sample` allows at most 1000 lines, each at most 4096
bytes, returning text when UTF-8 and exact stored-line hex. GPU candidate seek
integration is separate work and must account for masks, filtering and repeats.

Import computes checksums/counts/indexes while streaming, checks disk capacity and
size limits, and publishes only after all files are synced. Failed/cancelled imports
clean their temporary directory. Files are immutable through the tool; an external
editor or administrator can still change them. `library verify` performs full
SHA-256 verification. Lightweight metadata reads are not full integrity scans.
Consumers must establish integrity before trusting a retained version and its index.

`library retain --id ID --reference NAME` and `release` manage explicit references.
Names use lowercase ASCII letters, digits, `-` and `_` only (1–180 bytes).
Other spellings are rejected, not case-folded, so Windows cannot merge distinct
references. Existing records must match their requested identity before mutation.
`delete --id ID --yes` refuses while any remain. The API must acquire/release job
references transactionally with its own job state and reconcile them after crashes.
The tool cannot infer which external process is still using a file. `library list`
reports ready versions and available disk capacity; no automatic deletion occurs.

The catalog's archive/ready directories are separate from immutable versions.
Explicitly register extracted files to make them reusable versions. Deleting a
catalog archive or ready directory does not delete registered copies. Registering
needs temporary copy space, and preparation additionally needs deduplication space.
Downloads and extraction use their catalog limits. The v2 API enforces a
per-version size limit and free-space reserve, serializes library mutations while
recovery is idle, and reconciles task/job references after restart. It has no
wordlist-upload endpoint; see [v2 integration](v2-release.md).

For example, RockYou2024's archive (~43 GB), extracted source (~156 GB), and one
copying import (~156 GB) can require about **355 GB** at peak, plus metadata and
reserve. After successful registration, explicit catalog deletion can reclaim the
archive and extracted source while retaining the immutable version. There are no
additional full-file copies for each recovery job.
