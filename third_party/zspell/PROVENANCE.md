# zspell 0.5.5 source snapshot

Source: https://crates.io/crates/zspell/0.5.5
Upstream: https://github.com/pluots/zspell
Crate source revision: `e3e4c89792da5712916ec2838dbb3c0880052546`, directory `zspell`.
License: Apache-2.0, Copyright 2022 Trevor Gross; see LICENSE.

The core crate source, build metadata, README and license are retained. Upstream
benchmark and integration-test fixture payloads are excluded, including dictionaries
and literary text. The application supplies its own synthetic fixtures and a
separate Hunspell comparison. Crate archive SHA-256:
`1fd15eb5f5e7040be5fb1ad8ca0a8b4dd2ee7f6ee6f59d18a9b159bb12cb9b3a`.
Local variant identifier: `zspell-0.5.5+wifi2` in preparation provenance.

Local changes:

1. In `src/dict/rules_apply.rs`, compute a combinable suffix group's prefix/suffix
   cross product once per group. Upstream repeated the complete cross product
   inside the loop over matching suffix patterns, accumulating duplicate metadata
   quadratically. Evaluate combinations independently of an unprefixed stem match,
   since a prefix can affect the suffix's condition.
2. Treat the Hunspell addition field `0` as an empty affix in `new_parse`, rather
   than appending a literal digit. Independent Hunspell comparisons exposed this.
3. Make elided `ParseResult` lifetimes explicit for current Rust diagnostics.
4. Remove integration-test/benchmark target declarations and their fixture-based
   build-time test generator; retain the production autocfg checks.
5. Apply the repository's Rust formatting checks where needed.
6. Require prefix/suffix strip text to match and leave a nonempty remainder.
   The wrapper rejects `FULLSTRIP`; its supported subset uses Hunspell's default
   nonempty-stem behavior. Synthetic mismatched-strip and whole-stem cases were
   checked against Hunspell 1.7.2.
7. Expose compiled affix-rule lookup, pattern count and single-pattern application.
   The application can stream generation with cancellation/resource checks before
   every attempt, without constructing the upstream in-memory word map or metadata.

The wrapper accepts a deliberately restricted, validated Hunspell subset. It
excludes suggestion-only tables from generation, compiles rules once and selects an
entry's referenced groups. It sorts each entry's generated forms on disk, then applies
the explicit transformations and global deduplication. These wrapper choices are in
`src/preparation.rs`. Keep the upstream license and this patch provenance in packages.
