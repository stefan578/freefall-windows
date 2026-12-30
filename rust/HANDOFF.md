# Native Windows Rust checkpoint

This is a development preview. Read [PARITY.md](PARITY.md) for unresolved behavior.
The native executable does not start Python or Swift.

## Collected source validation

Windows x64, rustc 1.100.0 (0ef1bc386 2026-11-09), cargo 1.100.0.

    cargo test --manifest-path rust/Cargo.toml --locked --workspace -- --test-threads=1
    cargo clippy --manifest-path rust/Cargo.toml --locked --workspace --all-targets -- -D warnings
    cargo fmt --manifest-path rust/Cargo.toml --all -- --check

All passed. The native workspace has 126 passing tests: app 20, brain 28, desktop
15, runtime 63. Client checks additionally passed 118 core unit tests, 43 fake
session tests and 157 Windows unit tests. Fixture loops check 479 target-label cases, 473 local
decision cases and 284 task-list parser cases. Fixture cases are not counted as
separate Rust test functions.

Coverage includes provider HTTP/SSE contracts, realtime wire fixtures, native
ONNX preprocessor execution, owner-authenticated WebSocket/control sessions,
ACK/fresh-frame sequencing, queued recordings, cancellation, key redaction, all
six UI pages, confirmations, and GDI drawing memory output.
The current checks also cover nested TOML loading, custom provider routing,
runtime credential resolution, keyless providers, capture exclusions, frame
retention and session deadlines. Native clipboard support is compiled into
the GUI; interactive pasting of an API key has not been tested here.

An earlier release checkpoint built successfully and passed `doctor` and a
`run --fake --provider fake:demo` request with exit code 0. The package is rebuilt
from the published snapshot by the Native Windows Rust workflow; its run and
release metadata are the evidence for that downloadable binary.

## Build and test locally

    powershell -NoProfile -File scripts/build-windows-rust.ps1
    dist/windows-rust/freefall.exe doctor
    dist/windows-rust/freefall.exe run --fake --provider fake:demo --text "Show me a dry run" --seconds 20

Extract the full preview package before running `Start-Freefall.cmd`.
`DirectML.dll` and license notices ship beside the executable. Full speech
model weights are optional separate verified downloads.

## Not verified

No real desktop input, physical microphone/output device, paid provider account,
installed Codex CLI or full speech-model inference was exercised. The whole-app
rust-anything obligations/app-lift gate has not passed. Tests are not a claim of
full feature parity.

The supplied rust-anything skill guided source analysis and differential cases.
Its original-runtime test environment lives outside this repository and is not
required by the native application.

## Attribution and measurement

[CONTRIBUTORS.md](../CONTRIBUTORS.md) credits Olivia/stefan578, OpenAI Codex and
the original project. [CONTRIBUTIONS.md](../CONTRIBUTIONS.md) records diff counts
against the exact upstream baseline. The measurement script excludes its own
report; it separates Rust, fixtures, dependency data and documentation.
