# Port contribution measurements

Baseline: `07f946267b24154658c5506bef07ae13e83a074e`. Target: this port snapshot.

| Category | Changed files | Added lines | Removed lines |
|---|---:|---:|---:|
| Rust source and tests | 52 | 22802 | 23 |
| Cargo manifests | 6 | 138 | 4 |
| Lockfile | 1 | 4261 | 0 |
| Fixtures | 4 | 9503 | 0 |
| Documentation and packaging | 37 | 8506 | 793 |
| Binary assets | 3 | 0 | 0 |

Counts come from git diff --numstat --no-renames. Binary files have no line count.
Rust counts include code, comments, whitespace, tests and translated pattern tables.
Reference fixtures are counted separately. Cargo.lock is generated dependency data.
These counts describe the AI-assisted port changes, not personal typing or sole authorship.
The report excludes itself to avoid a recursive measurement.

Regenerate after a commit:

    powershell -NoProfile -File scripts/measure-rust-contributions.ps1 -OutputPath CONTRIBUTIONS.md

Collaboration and upstream attribution are recorded in [CONTRIBUTORS.md](CONTRIBUTORS.md).
