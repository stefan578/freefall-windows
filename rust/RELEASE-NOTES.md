# Freefall Windows Rust development preview

Download Freefall-Windows-Rust-x64.zip, extract the complete folder and double-click
Start-Freefall.cmd. Keep DirectML.dll beside freefall.exe. This is an unsigned
Windows 11 x64 development build.

The package includes the native Rust GUI, Windows capture and input backend,
planner and decision adapters, TOML settings, voice adapters and local MCP tools.
Python and Swift are not required. Full speech model weights are optional verified
downloads and are not bundled.

Begin with the simulated desktop and fake:demo. It captures nothing and sends no
mouse or keyboard input. Configure a provider in Settings before a real session.
Native clipboard support is enabled, including Ctrl+V in the API key field.
Saved keys use Windows Credential Manager.

For an installed Codex CLI, choose planner codex:default and decider local. Supply
the absolute codex.exe path, or use trusted automatic discovery. The CLI uses its
own provider and login. This build fixes a false signed-out error for configured
providers that explicitly require no OpenAI authentication. A custom provider can
still return its own network or account error.

The included config.toml is a NVIDIA vision example. Load it using
freefall.exe --config ./config.toml gui, or choose the NVIDIA preset. The standard
launcher uses saved user configuration. NVIDIA access needs a working account
and API key and is subject to service limits.

The active repository now opens as a Windows Rust project with a root Cargo
workspace. Original macOS/Python source and history remain on
archive/macos-upstream-and-history with their original license and credits.

Each published ZIP is built from its tag's source commit after the Windows
workflow's format, strict Clippy, native tests, optimized build and offline
fake-desktop smoke checks pass. Inspect that run for its exact validation result.
Successful real model completion, real desktop input, physical audio devices,
full speech inference and whole-application parity remain unverified. See
rust/HANDOFF.md and rust/PARITY.md in the source repository.

Windows port owner: stefan578 (Olivia).
AI-assisted implementation: OpenAI Codex (olliE).
Provider preset and model routing reference: DeepSeek.
Original Freefall authors and MIT license are retained.
