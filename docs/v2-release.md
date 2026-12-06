# Coordinated v2 release — 2026-12-03

Use this matched set for the v2 service and CLI:

| Project | Version |
| --- | --- |
| [wifi-gpu-public](https://github.com/securecodelabs/wifi-gpu-public/releases/tag/v0.18.0) | 0.18.0 |
| [wifi-wordlists-public](https://github.com/securecodelabs/wifi-wordlists-public/releases/tag/v0.10.2) | 0.10.2 |
| [wifi-cap2hashcat-public](https://github.com/securecodelabs/wifi-cap2hashcat-public/releases/tag/v0.4.1) | 0.4.1 |
| [wifi-recovery-api-public](https://github.com/securecodelabs/wifi-recovery-api-public/releases/tag/v0.4.1) | 0.4.1 |
| [wifi-recovery-client-public](https://github.com/securecodelabs/wifi-recovery-client-public/releases/tag/v0.6.0) | 0.6.0 |
| [wifi-recovery-deploy-public](https://github.com/securecodelabs/wifi-recovery-deploy-public/releases/tag/v0.3.3) | 0.3.3 |

The engine, API and client use protocol/checkpoint v2. The helper's catalog,
library and preparation formats have their own versions. Old command aliases,
v1 HTTP routes, v1 checkpoints and v1 job storage are not supported. For a first v1-to-v2 transition, start the
API with fresh storage; keep old data separately for historical results or rollback.

## Concurrent output publication

Converter 0.4.1 and helper 0.10.2 lock both output destinations until publication
finishes. A competing writer to either file fails with `Output is busy` before
publishing; retry once the current writer finishes. This also covers exports
from separate library directories. Unrelated destinations remain independent.
Persistent `.wifi-output-locks` directories must remain in place while commands
may run. Locks release automatically on process exit. This is concurrency
protection, not an atomic two-file transaction against I/O errors or power loss.
Existing v2 jobs, wordlists and command options remain unchanged.

## Download and unpack progress

Helper 0.10.1 uses `done`, `total`, and `unit: "bytes"` for catalog operations.
API 0.4.1 and client 0.6.0 already support these fields, restoring counters in
normal, detailed and watch reports. Unknown totals remain `null`; estimated
extraction totals and rate, timing, file and resume metadata are preserved.
There are no `bytes_done`/`bytes_total` aliases. Previously stored task snapshots
are not rewritten; new helper events use the corrected fields. Existing wordlists
and v2 job data can be retained during this update.

## Preparation progress

Helper 0.10.0, client 0.6.0 and API 0.4.1 provide compact preparation reports:
completed-entry percentage, form counts, elapsed time, separate saving progress
and a final manifest summary. Options and task identity appear once during watch;
`--details` and `--json` retain diagnostic and machine output. The client catalog
filter is now `--catalog-id`; `wordlists catalog --id` is rejected. Duplicate case
choices and zero maximum word bytes fail before creating an API task.
Generated word bytes, immutable IDs and stored v2 data are unchanged.

## Dictionary substitutions

Helper 0.9.0, API 0.4.0 and client 0.5.0 add explicit `--leet` or repeated
`--substitute FROM=TO` preparation options. Originals are retained alongside
one combined substituted variant; mappings are simultaneous and case-sensitive.
The preset maps A/a=4, E/e=3, I/i=1, O/o=0, S/s=5 and T/t=7. It cannot be
combined with custom mappings. Prepared versions record the resolved mappings.
Preparation without substitutions preserves existing wordlist IDs. Existing
v2 storage is retained; no data migration or re-preparation is required.
Use the matched helper/API/client versions above for this feature.

## Explicit searches

Choose `--mode wordlist`, `mask`, `append` or `prepend`. The API/client forward
ordered sources, custom character sets, offsets, candidate/time budgets, nonce
correction and applicable CPU/GPU tuning. Wordlists are immutable server versions,
selected with `--wordlist-id`; dictionary contents are never uploaded per job.

`?H{10}` means ten uppercase hexadecimal positions. `?d{0,4}` means zero
through four digits, including leading zeros and the unchanged base word. These
bounded repetitions are a wifi-gpu extension, **not Hashcat syntax**. Use explicit
`--increment --increment-min 0 --increment-max 4` with `?d?d?d?d` when that
notation is preferred; do not combine increment and repetition. Passwords are
filtered after combination to 8–63 bytes. Raw positions and tested candidates
are reported separately.

```powershell
$client = '.\wifi-recovery-client.exe'
$env:WIFI_RECOVERY_URL = 'http://127.0.0.1:8080'
& $client preview --mode mask --mask '?H{10}'
& $client submit '.\synthetic.hc22000' --mode mask --mask 'ABCD?H{4}'
& $client wordlists catalog
& $client wordlists download --catalog-id libreoffice-lt
& $client wordlists task --watch
& $client wordlists prepare --catalog-id libreoffice-lt --case original,capitalize --transliteration both
& $client wordlists task --watch
& $client wordlists list
# Set $wordlistId to the prepared version ID returned above.
& $client preview --mode append --wordlist-id $wordlistId --mask '?d{0,4}'
```

Only one library mutation can run, and recovery must be idle. There is no import
queue or wordlist-upload endpoint. Catalog download, unpack, registration and
Lithuanian preparation run on the server. Custom manual imports require the API
and its workers stopped. Job references prevent deletion of a list still in use.
Large lists need room for downloads, extraction, staging and the immutable copy.

Status/watch show a compact report with the latest batch candidate. Results show
readable recovered values. `--details` adds diagnostics; `--json` retains the wire
format, including decimal-string u64 counters. Ctrl+C detaches a watch; use `stop`
to stop recovery. Resume retains inputs and accepts explicit execution/budget overrides.

## Validation and deployment

The pre-release source passed native Windows and Linux builds, formatting,
Clippy/complexity, security checks, sanitizer tests and matched executable tests.
Synthetic PCAP/PCAPNG, UTF-8 passwords, all four search modes, library lifecycle,
crash recovery, stop/resume and corrupt-checkpoint rejection were exercised.
On an RX 9060 XT / HIP 7.2, two 67,108,864-candidate exact-nonce WPA2 tests
averaged 662.834 and 660.161 kH/s; both sustained measurements also exceeded
650 kH/s. These are pre-release source measurements for that workload, not a
guarantee for every capture. Published-artifact and deployment results belong in
the release notes after those checks finish.

Deploy only checksum-pinned assets from the matched releases. Confirm recovery
and library work are idle, preserve the old service configuration and stopped
data, and activate v2 with fresh `data-v2`. Verify actual recovery, restart
persistence and unchanged redeployment. The deployment role retains immutable
application/runtime directories and restores the previous unit/link if activation
fails; data backups remain the operator's responsibility.

## Linux CPU compatibility correction

The 0.8.0 published Linux helper could execute AVX during preparation on a CPU
without AVX, causing SIGILL. Version 0.8.1 pins the Rust and native C build
baseline and tests preparation without AVX in CI and release packaging. Use
deployment 0.1.1 for the corrected immutable helper pins. Other executable
versions and library formats are unchanged.
