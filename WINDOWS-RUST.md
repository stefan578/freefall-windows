# Freefall native Rust for Windows

Development preview: [downloads](https://github.com/stefan578/freefall-windows/releases),
[contributors](CONTRIBUTORS.md), [measured changes](CONTRIBUTIONS.md).

The native application is built from rust/. The original Python and Swift
sources remain in this checkout as a behavior reference. The native executable
does not start Python or Swift and does not need either runtime installed.

## Start

Open Start-Freefall.cmd in the portable package, or run freefall.exe gui.
The first run offers a simulated desktop with fake:demo. Choose Settings to
enter a real provider as vendor:model and save its API key in Windows
Credential Manager. Environment-variable keys also work.
Clipboard support is enabled for text fields, including the password field.
Click the API key field and use Ctrl+V, then Save key.

The package also includes a NVIDIA vision configuration. To load it explicitly
from PowerShell in the extracted folder, run:

    ./freefall.exe --config ./config.toml gui

Or use the NVIDIA preset in Settings and save the `nvidia` API key there.
`Start-Freefall.cmd` uses normal user configuration discovery; it does not
automatically load the package's config.toml. See [configuration](CONFIGURATION.md).

In Task, choose Dry run, Guide, Background or Drive. Private app binds to one
running application by name or pid:N. Background requires a target app.
Each real run requires acceptance of the displayed data destination; Drive
has a separate control approval. Stop or Esc twice ends the session.

## Build

Windows x64, tested with Rust 1.100.0, Visual Studio C++ build tools and a Windows SDK.
The dependency graph is pinned by rust/Cargo.lock.

    powershell -NoProfile -File scripts/build-windows-rust.ps1

Direct commands:

    cargo test --manifest-path rust/Cargo.toml --locked --workspace -- --test-threads=1
    cargo build --manifest-path rust/Cargo.toml --locked --release -p freefall-app --bin freefall

## Offline check

    freefall.exe doctor
    freefall.exe run --fake --provider fake:demo --text "Show me a dry run"

These commands need no API key. The simulated desktop captures nothing and
posts no input. A successful demo does not test real desktop input or model access.

## Configuration and data

The default configuration file is %APPDATA%/Freefall/config.toml. The original
%USERPROFILE%/.config/freefall/config.toml is a fallback when the default file
is absent. FREEFALL_CONFIG or --config selects a file explicitly. API key values
are not serialized there. The native desktop keeps its own notes, saved requests and
optional history under %LOCALAPPDATA%/Freefall/native/desktop.json.

Speech recording begins only after an explicit Record or Live action. Push to
talk produces a transcript for review. Speech-to-text uses the configured
provider. whisper-local uses a loopback transcription endpoint. Spoken
answers use Windows SAPI; Live audio uses the model audio stream.

Ctrl+Space toggles recording. The Windows tray menu opens the app, records voice,
opens Settings, stops the session, or quits. Live uses the separately displayed
realtime destination. Stop speaking clears both SAPI and streamed model audio.

On-device speech models can be managed in Voice or from the terminal:

    freefall.exe speech-models list
    freefall.exe speech-models download parakeet:v3
    freefall.exe --stt parakeet:v3 run --fake --voice-file request.wav

Downloads are verified against the catalog's size and SHA-256. Weights are not in
the portable package. Models default to %USERPROFILE%/.freefall/models;
FREEFALL_MODELS_DIR selects another directory. Keep packaged DLL files beside
freefall.exe; the ONNX Runtime build uses DirectML.dll as a native dependency.

## MCP

In Task, select the app and mode, enable local MCP access, accept the displayed
sharing details, and press Start sharing. Configure an MCP client to run:

    freefall.exe mcp

Or run the loopback HTTP transport and connect the MCP client to `/mcp`:

    freefall.exe mcp --http 127.0.0.1:8765

Both transports expose observe, run_task, task_status, tasks, act, point, decide,
stop, and set_mode under their original freefall_ tool names. It connects only to
the active app session. It does not start hidden capture. Changing an input mode
requires restarting sharing in the app. Stop removes its local control descriptor.
The descriptor is protected for the current Windows user and SYSTEM.

Codex supports trusted executable discovery for supported installer/npm/Store
locations and absolute PATH directories. An explicit absolute `codex_bin` takes
precedence. Discovery does not execute a CLI during a capture-free doctor check.

## Validation status

This is an active whole-application migration. rust/MAP.md, rust/HANDOFF.md
and rust/PARITY.md record implemented behavior and outstanding parity work.
Build success is not a claim that every macOS feature has been reproduced.
