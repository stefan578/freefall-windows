# Freefall Windows setup

[Latest Windows download](https://github.com/stefan578/freefall-windows/releases/latest) · [Configuration](CONFIGURATION.md) · [Validation](rust/HANDOFF.md)

This is the native Rust Windows 11 x64 application. Python and Swift are not
runtime dependencies. Original platform implementations are retained on the
[archive branch](https://github.com/stefan578/freefall-windows/tree/archive/macos-upstream-and-history).

## Start the portable application

Extract the complete Freefall-Windows-Rust-x64.zip folder. Double-click
Start-Freefall.cmd, or run freefall.exe gui. Keep DirectML.dll and the license
notices beside freefall.exe.

The first run offers a simulated desktop with fake:demo. Open Setup to choose a
real provider from the quick-setup presets (Codex CLI, NVIDIA, OpenAI, Anthropic,
Gemini, OpenRouter, DeepSeek, Ollama or Offline demo), add an API key, fetch
models and test the connection. To paste a key, click its field, press Ctrl+V
and select Save key.

The package's config.toml is a NVIDIA vision example. Load it explicitly with:

    ./freefall.exe --config ./config.toml gui

Start-Freefall.cmd uses normal user configuration discovery; it does not load the
packaged example automatically. NVIDIA requires its own working account and key.

In Task, choose Dry run, Guide, Background or Drive. Private app binds to one
running application by name or pid:N. Background requires a target app. Real
sharing requires acceptance of the displayed destination; Drive has a separate
control approval. Stop or Esc twice ends the session. A configured general.dry_run
also prevents input when another mode is selected.

## Codex CLI

Freefall can launch an installed Codex CLI through its app-server interface.
It preserves that CLI's configured model provider and authentication.

Set these values in Settings, then select Save settings:

| Field | Value |
|---|---|
| Planner | codex:default, or codex:MODEL using a model available to your CLI |
| Decider | local |
| Absolute path to codex.exe | The installed native executable, without surrounding quotes |
| Working folder | Blank for %LOCALAPPDATA%/Freefall/codex-work |
| Speech provider | off for a text-only initial test |

From PowerShell, locate and inspect the installed CLI:

    (Get-Command codex.exe).Source
    codex --version
    codex login status

Use codex login when the selected provider requires ChatGPT sign-in. A custom
Codex provider can legitimately report that no OpenAI login is required. Freefall
accepts that state; provider request failures are still separate errors.

Test the planner without screen capture or input:

    ./freefall.exe --provider codex:default --decider local --stt off --dry-run bench --text 'Reply with exactly OK.'

An explicit executable can also be supplied through FREEFALL_CODEX_BIN. Supported
installer/npm/Store locations and absolute PATH directories are checked for a
trusted executable. The capture-free doctor command does not execute Codex.

If a custom CLI provider fails, fix that provider or use a separate CODEX_HOME
profile and authenticate there. Keep the same CODEX_HOME for login and Freefall
launch. Do not copy API keys into Freefall's Codex fields.

## Build from source

Use Windows x64, Rust 1.100.0, Visual Studio C++ build tools and a Windows SDK.
Dependencies are pinned in the root Cargo.lock. Run from the repository root:

    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace -- --test-threads=1
    powershell -NoProfile -File scripts/build-windows-rust.ps1

The package is written to dist/windows-rust. Direct compilation is also available:

    cargo build --locked --release -p freefall-app --bin freefall

## Offline checks

    ./freefall.exe doctor
    ./freefall.exe run --fake --provider fake:demo --text 'Show me a dry run'

These commands need no API key. The simulated desktop captures nothing and posts
no input. A successful demo does not verify a real desktop or provider account.

## Configuration and data

The default configuration is %APPDATA%/Freefall/config.toml. The original
%USERPROFILE%/.config/freefall/config.toml is a fallback. FREEFALL_CONFIG or
--config selects a file explicitly. API key values are not serialized there.
Notes, saved requests and optional history use
%LOCALAPPDATA%/Freefall/native/desktop.json.

Recording starts after an explicit Record or Live action. Push to talk produces
a transcript for review. Ctrl+Space toggles recording. Spoken answers use Windows
SAPI; Live audio uses the selected model stream. Stop speaking clears both queues.

Manage optional on-device speech models in Voice or from the terminal:

    ./freefall.exe speech-models list
    ./freefall.exe speech-models download parakeet:v3
    ./freefall.exe --stt parakeet:v3 run --fake --voice-file request.wav

Downloads are verified against catalog size and SHA-256. Full model weights are
not bundled. Their default folder is %USERPROFILE%/.freefall/models;
FREEFALL_MODELS_DIR selects another location.

## MCP

In Task, select the app and mode, enable local MCP access, accept the displayed
sharing details and select Start sharing. Configure a client to run:

    freefall.exe mcp

The loopback HTTP alternative is:

    freefall.exe mcp --http 127.0.0.1:8765

Connect to /mcp. Both transports expose the original nine freefall_ tools for
observation, tasks, actions, decisions and stopping. They connect only to the
active app session. Changing input mode requires restarting sharing. Stop removes
the control descriptor, whose Windows access list permits the current user and
SYSTEM.

## Validation boundary

This is a development preview. The [handoff](rust/HANDOFF.md) records collected
checks. The [parity ledger](rust/PARITY.md) lists behavior still awaiting a real
Windows session and complete whole-application verification.
