# Public source boundary

- This is a public repository created from an explicitly selected source snapshot.
- Never copy private Git history, downloaded libraries, captures, operational logs,
  credentials, benchmark archives or unrelated working-tree edits into this repository.
- Review all outgoing commits, retain licenses/provenance, and use synthetic fixtures.
- Do not attach personal/self-hosted runners to public pull requests.
- Keep generated wordlists and caches ignored. Source publication does not authorize a release.

# Linux development environment

- On Windows, prefer WSL Containers (`wslc.exe`) for local Linux builds, tests, and isolated Linux tooling. Use this in place of a long-lived WSL distribution or Docker Desktop for these tasks.
- Use native Windows tooling for Windows builds and tests. Keep hardware-dependent validation on a supported target host when the required GPU or runtime is unavailable in local containers.
- If `wslc` is unavailable, fall back to an existing WSL distribution and mention the fallback. Also allow a fallback when explicitly requested or when a concrete `wslc` limitation prevents the task; explain the limitation.
- This preference covers local development and testing. It does not authorize publishing container images or changing deployment or release workflows.
