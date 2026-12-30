# Freefall Windows

**Native Rust desktop and voice agent for Windows 11 x64.**

[Download the latest Windows build](https://github.com/stefan578/freefall-windows/releases/latest) · [Windows setup](WINDOWS-RUST.md) · [Configuration](CONFIGURATION.md) · [Build status](https://github.com/stefan578/freefall-windows/actions/workflows/windows-rust.yml)

Freefall includes a Rust desktop UI, planner and decision routing, Windows screen
capture, UI Automation, overlays, voice adapters and local MCP tools. The Windows
application runs without Python or Swift.

**Development preview.** Native builds and automated tests are checked. Complete
feature parity, real desktop input and physical audio devices still need
validation. The [parity ledger](rust/PARITY.md) records those limits.

## Download and run

1. Open the [latest Windows release](https://github.com/stefan578/freefall-windows/releases/latest).
2. Download Freefall-Windows-Rust-x64.zip and extract the complete folder.
3. Double-click Start-Freefall.cmd, or run freefall.exe gui.
4. Keep DirectML.dll beside freefall.exe. Begin with the simulated desktop and
   fake:demo, then configure a provider in Settings.

Settings supports API keys in Windows Credential Manager and an installed Codex
CLI. For Codex, select planner codex:default, decider local and your absolute
codex.exe path. Leave the working folder blank to use Freefall's separate work
folder. Codex uses its own configured provider and authentication; no Freefall
API key is needed for this route. See [Codex setup](WINDOWS-RUST.md#codex-cli).

The checked-in config.toml is a separate NVIDIA vision example. Load it with
freefall.exe --config ./config.toml gui, or choose the NVIDIA preset in Settings.
The standard launcher uses your saved user configuration.

## Build on Windows

Install Rust 1.100.0 for x86_64-pc-windows-msvc, Visual Studio C++ build tools and a
Windows SDK. From the repository root:

    cargo test --locked --workspace -- --test-threads=1
    powershell -NoProfile -File scripts/build-windows-rust.ps1
    ./dist/windows-rust/freefall.exe doctor
    ./dist/windows-rust/freefall.exe run --fake --provider fake:demo --text 'Show me a dry run'

Cargo.toml and Cargo.lock at the root define the native application workspace.
The Windows workflow checks formatting, strict Clippy, native tests, optimized
compilation and an offline desktop smoke before publishing a downloadable build.

## Source layout

| Path | Windows component |
|---|---|
| rust/app | Native GUI, tray, audio output, CLI and MCP transports |
| rust/brain | Planner sessions, confirmations and local control |
| rust/desktop | Desktop session boundary and overlays |
| rust/runtime | TOML settings, providers, Codex CLI and speech engines |
| clients | Shared Rust protocol, parsing, gates and Windows integration |
| scripts | Windows builds and contribution measurements |

## Windows port credits

| Contributor | Role |
|---|---|
| **[stefan578](https://github.com/stefan578) — Olivia** | Port owner, requirements, design decisions and application testing |
| **OpenAI Codex — olliE** | AI-assisted Rust implementation, Windows integration, tests, packaging and documentation |
| **DeepSeek** | Provider preset and model routing reference |

[Measured contributions](CONTRIBUTIONS.md) distinguish Rust code, fixtures,
dependency data and documentation. GitHub's sidebar also includes authors from
the preserved upstream commit history; this table identifies this port's
collaborators.

The original Freefall source and MIT attribution are preserved in the
[archive branch](https://github.com/stefan578/freefall-windows/tree/archive/macos-upstream-and-history).
The active main branch contains the Windows project. See [provenance](UPSTREAM.md),
[all credits](CONTRIBUTORS.md) and the original [LICENSE](LICENSE).
