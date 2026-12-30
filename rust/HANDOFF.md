# Native Windows Rust checkpoint

This is a development preview. [PARITY.md](PARITY.md) lists unresolved behavior.
The executable uses native Rust application crates and Windows integration.

## Collected validation

The migration checkpoint used Windows x64, rustc 1.100.0
(0ef1bc386 2026-11-09) and cargo 1.100.0. Its full native workspace passed 126 tests:
app 20, brain 28, desktop 15 and runtime 63. Client checks additionally passed 118
core unit tests, 43 fake-session tests and 157 Windows unit tests. Fixture loops
cover 479 target-label cases, 473 local-decision cases and 284 task-list parser
cases; those loops are not separate Rust test functions.

The subsequent Codex preflight fix and UI rebuild add runtime and UI tests. Its
optimized Windows build, all runtime tests and strict Clippy passed locally. The
full native test inventory passes serially; the root-workspace layout passes its
own full checks before publication.

Coverage includes provider HTTP/SSE contracts, realtime wire fixtures, native
ONNX preprocessors, owner-authenticated control sessions, ACK/fresh-frame
sequencing, cancellation, key redaction, six UI pages, confirmation rendering and
memory GDI drawing. TOML tests cover provider routing, runtime credential
resolution, optional authentication, capture exclusions and session deadlines.
Native clipboard support is compiled in; Ctrl+V, Shift+Insert, explicit Paste and
Copy buttons are unit-tested (5 clipboard tests pass). Interactive GUI paste awaits
manual verification.

The installed Codex CLI was found and exercised through its app-server. Its
configured custom provider returned HTTP 403 during a text-only model probe.
That verifies executable startup and provider failure handling, not successful
model completion. A separate ChatGPT profile still needs interactive sign-in.

## Validate this checkout

Run from the repository root:

    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace -- --test-threads=1
    powershell -NoProfile -File scripts/build-windows-rust.ps1 -SkipTests
    ./dist/windows-rust/freefall.exe doctor
    ./dist/windows-rust/freefall.exe run --fake --provider fake:demo --text 'Show me a dry run' --seconds 20

The Windows workflow records results for its exact source commit before publishing
the portable ZIP and SHA256SUMS. Extract the complete package before launching.
Keep DirectML.dll and license notices beside freefall.exe. Full speech model
weights are optional separate verified downloads.

## Remaining validation

Real desktop input, physical microphone/output devices, successful real provider
calls and full speech-model inference remain unverified. The whole-application
rust-anything obligations/app-lift gate has not passed. Unit and integration tests
do not establish full parity with the original app.

The original runtime and optional Python differential suites are archived as
reference. They are not required by the active native application's build.

## Attribution

[CONTRIBUTORS.md](../CONTRIBUTORS.md) identifies Olivia/stefan578, OpenAI Codex and
the original project. [CONTRIBUTIONS.md](../CONTRIBUTIONS.md) pins contribution
measurements to exact revisions and separates source from generated data.
