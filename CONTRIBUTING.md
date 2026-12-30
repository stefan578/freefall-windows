# Contributing to Freefall Windows

This branch develops the native Rust Windows application. Historical Python and
macOS sources are available on the archive/macos-upstream-and-history branch.

## Development setup

Use Windows 11 x64, Rust 1.100.0 for x86_64-pc-windows-msvc, Visual Studio C++ build
tools and a Windows SDK. From the checkout root:

    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace -- --test-threads=1
    powershell -NoProfile -File scripts/build-windows-rust.ps1 -SkipTests

Dependencies are pinned in Cargo.toml and Cargo.lock. Keep versions exact and
explain dependency changes. Build and runtime layout are in WINDOWS-RUST.md.

## Pull requests

Describe the failing behavior, the resulting change and the commands used to
verify it. For a bug, include a focused regression test where practical. For UI,
capture, input or audio changes, state which behavior was tested on a real Windows
machine and which behavior remains unverified. Include a screenshot or recording
when it makes the change easier to assess.

Keep tests offline by default: synthetic frames, fake providers and loopback
servers. Real account calls, desktop input and audio devices require an explicit
manual test. Never commit API keys, credentials, private screenshots or user logs.

Keep scope focused. Preserve dry-run enforcement, cancellation, input release,
confirmation handling, capture exclusions and credential redaction. A compiled
binary is not evidence of full desktop behavior; report each check accurately.

AI-assisted changes are welcome. Name the tool and describe its role. Do not
include private reasoning or unredacted conversation transcripts. Attribution is
recorded in CONTRIBUTORS.md; contribution measurements must identify their exact
Git revisions and keep generated data separate from Rust source.

## Releases and issue reports

The Windows workflow builds and tests portable release packages. Do not publish
untested binaries under an existing tag. Report ordinary bugs in this repository's
Issues with Windows version, executable version, selected provider and a redacted
reproduction. Follow SECURITY.md for sensitive reports.
