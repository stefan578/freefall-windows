# Windows port contribution measurements

These counts describe an identified migration checkpoint, not a live personal
line counter. Archiving legacy files is repository maintenance and earns no new
Rust implementation credit.

## Migration checkpoint

Baseline: 07f946267b24154658c5506bef07ae13e83a074e.
Measured target: b3ebf3b310f31060728715497d85f24926b1125a.

| Category | Changed files | Added lines | Removed lines |
|---|---:|---:|---:|
| Rust source and tests | 61 | 25329 | 33 |
| Cargo manifests | 6 | 139 | 4 |
| Lockfile | 1 | 4624 | 0 |
| Fixtures | 4 | 9503 | 0 |
| Documentation and packaging | 40 | 9400 | 1442 |
| Binary assets | 3 | 0 | 0 |

Counts use git diff --numstat --no-renames, excluding this report. Rust includes
code, comments, whitespace, tests and translated pattern tables. Reference
fixtures and generated Cargo.lock data are separate categories. Binary files
have no line count. These are AI-assisted port changes, not sole authorship or
independent hand-writing claims.

## Subsequent Codex fix

Commit be0eabbd6850b72194a301f1556b9006d0bc7b6c changed one Rust file: 30 added
lines and 3 removed lines. It accepts the CLI's explicit no-OpenAI-auth provider
state and adds two regression tests. It does not count provider service failures
as successful integration tests.

## Reproduce measurements

The checkpoint report can be regenerated without including the later archive
cleanup:

    powershell -NoProfile -File scripts/measure-rust-contributions.ps1 -BaseRef 07f946267b24154658c5506bef07ae13e83a074e -TargetRef b3ebf3b310f31060728715497d85f24926b1125a

Inspect a later implementation change directly:

    git show --numstat be0eabbd6850b72194a301f1556b9006d0bc7b6c -- rust/runtime/src/codex.rs

[CONTRIBUTORS.md](CONTRIBUTORS.md) records Olivia's ownership and direction, Codex's
AI-assisted implementation role and the original upstream attribution. GitHub's
historical contributor graph is computed separately.
