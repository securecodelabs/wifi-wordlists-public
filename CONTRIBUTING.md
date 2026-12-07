# Contributing

Use synthetic fixtures and run relevant local checks before opening a pull request:

```text
cargo +1.93.0 fmt --all -- --check
cargo +1.93.0 clippy --locked --all-targets -- -D warnings
cargo +1.93.0 test --locked --all-targets
cargo fetch --locked
python scripts/dependency-licenses.py --check
python -m unittest discover -s tests -p test_release_packaging.py -v
python scripts/ci_security.py
```

Install the pinned Python dependencies in `.github/requirements-ci.txt` for the
security checks. Audit locked Rust dependencies with cargo-audit. Windows builds
run natively. Local Linux builds/tests use `wslc` where available; explain a concrete
limitation before falling back to an existing WSL distribution. Public CI uses only
GitHub-hosted runners. Tests must not require downloading large wordlists.

Changes to preparation order, interpretation, normalization or indexing require
versioned metadata and independent expected-output tests. Do not silently change a
registered wordlist version. Exercise cancellation, integrity failures and disk limits.
Use PRs for changes to protected `main` and retain required CI checks.

Contributions are under Apache-2.0. Preserve third-party attribution and contribute
only material you have the right to publish. Never import private Git history,
downloaded collections, real captures, credentials, operational logs or unrelated
private working-tree edits. Review every outgoing commit before publication.

Source publication does not create a release. Tags and release workflows require
an explicit release request and passing builds, tests, security/license checks.
After local validation and merging the reviewed changes, push a version tag
matching the package version. The tag starts the Release workflow, which checks,
builds, packages and publishes the release. Let GitHub Actions publish; do not
create the same release locally. Verify the published artifacts before deployment.
Published assets are immutable.

CI checks out the event commit SHA. Releases resolve the version tag once and
pass that SHA to every check and build, then recheck the tag before publication.
A moved tag fails the release instead of mixing source revisions.
Both named platform artifacts and their checksums must be present before
publication; retry all builds if an earlier artifact has expired.
