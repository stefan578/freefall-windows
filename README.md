# Freefall for Windows — Rust

A native Rust Windows port of [Freefall](https://github.com/walidboulanouar/freefall),
with a desktop UI, planner and decision routing, voice adapters, screen capture,
UI Automation, overlays and MCP tools. Python and Swift are not required to run
the native package.

**Development preview.** The application builds and its native tests pass.
Complete macOS feature parity and real desktop/voice/provider validation remain
open. Read the [validation ledger](rust/PARITY.md).

## Download and run

1. Open [Releases](https://github.com/stefan578/freefall-windows/releases).
2. Download `Freefall-Windows-Rust-x64.zip` and extract the complete folder.
3. Run `Start-Freefall.cmd`. Keep `DirectML.dll` beside `freefall.exe`.
4. Start with the simulated desktop and `fake:demo`. Then choose a provider and
   review the sharing details before starting a real session.

The [Windows build workflow](https://github.com/stefan578/freefall-windows/actions/workflows/windows-rust.yml)
publishes a preview only after formatting, strict Clippy, native tests, release
compilation and an offline fake-desktop smoke pass. A failed run has no release.

## Port contributors

| Contributor | Role in this Windows Rust port |
|---|---|
| **[stefan578](https://github.com/stefan578) — Olivia** | Project owner, requirements, design decisions and application testing |
| **OpenAI Codex — olliE** | AI-assisted Rust implementation, Windows integration, regression tests, packaging and documentation |

The port's implementation credits are explicit. [Measured contributions](CONTRIBUTIONS.md)
separate Rust source/tests, fixtures, dependency files and documentation against
the exact upstream baseline. Added lines include ported patterns and tests; they
are not a claim of personal typing or sole authorship.

GitHub's sidebar aggregates historical commit identities and can include the
upstream authors and their tools. It is not a manually maintained team list.
The table above identifies the collaborators for **this port**.

## Build from source

Windows x64, Rust 1.100.0, Visual Studio C++ build tools and a Windows SDK:

```powershell
powershell -NoProfile -File scripts/build-windows-rust.ps1
./dist/windows-rust/freefall.exe doctor
./dist/windows-rust/freefall.exe run --fake --provider fake:demo --text 'Show me a dry run'
```

See [Windows usage](WINDOWS-RUST.md), [configuration](CONFIGURATION.md),
[current handoff](rust/HANDOFF.md), and [open parity work](rust/PARITY.md).
Stop or Esc twice ends sharing and input. Ctrl+Space toggles voice recording.

## Original project

Based on `walidboulanouar/freefall` at
`07f946267b24154658c5506bef07ae13e83a074e`. Original authors, source and Git
history are preserved. Their MIT [LICENSE](LICENSE) remains in place.
See [source provenance](UPSTREAM.md), [all credits](CONTRIBUTORS.md), and the
[unchanged upstream README](docs/UPSTREAM-README.md).
