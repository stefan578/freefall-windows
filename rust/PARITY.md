# Native Windows parity ledger

Reference: walidboulanouar/freefall commit 07f946267b24154658c5506bef07ae13e83a074e.
The original source and reference suites are retained on the
[`archive/macos-upstream-and-history` branch](https://github.com/stefan578/freefall-windows/tree/archive/macos-upstream-and-history).
This ledger distinguishes implemented native code, fixture evidence, and behavior
that still needs a real Windows session. Compilation is not proof of complete parity.

## Native implementation

| Area | Native paths | Evidence and limit |
|---|---|---|
| Configuration and credentials | runtime/src/config.rs, credentials.rs | TOML, environment overrides, atomic save, Windows Credential Manager; secret values omitted from serialized configuration |
| Planner model streaming | runtime/src/providers.rs, codex.rs, gemini_actions.rs | Native HTTP/SSE and Codex app-server adapters; mocked provider contracts; paid credentials and real model behavior untested |
| Typed decisions | runtime/src/decisions.rs | Dedicated provider contracts and strict output validation; integration fixtures |
| Cloud speech recognition | runtime/src/audio.rs | Native PCM/WAV and provider requests, including loopback whisper-local; fixture transport tests |
| On-device speech recognition | runtime/src/local_speech.rs, speech_models.rs | Pinned model catalog, verified downloads and native ONNX decoders; bundled preprocessors run on CPU; full model weights/inference untested |
| Live voice | runtime/src/realtime.rs, brain/src/live.rs | OpenAI/Gemini/Qwen native wire adapters, bounded queues and tool handoff; local wire fixtures, no real microphone/provider test |
| Planner sessions | brain/src/session.rs | Loopback WebSocket, owner proof, bounded tasks/frames/audio, cancellation, confirmation, command ACK and fresh-frame sequencing |
| Safety and parsing | clients/brain/gate, clients/brain/lines, brain/src/gate.rs, local.rs | Existing Rust parser/gate reused; native semantic normalization checked against extracted reference cases |
| Windows desktop boundary | clients/windows, clients/core | Windows.Graphics.Capture, UI Automation, input/takeover, process-bound private capture; compilation and fake-session tests, no real input smoke |
| Drawing and answer cards | desktop/src/overlay, clients/core/src/drawing.rs | Every shared drawing shape, private/secure-region clipping, expiry, element/window tracking, dismissal and answer controls; memory GDI tests |
| Desktop application | app/src/ui.rs, platform.rs | Native egui UI, sidebar navigation with Setup, Task, Voice, History, Saved, Notes and Settings; confirmations, tray, Ctrl+Space, notes, saved requests, history, settings and provider setup; all seven pages and clipboard paste render in headless tests; interactive desktop smoke pending |
| Local voice output | app/src/audio.rs | Windows SAPI and PCM output queues, cancellation and interruption; physical audio devices untested |
| MCP tools | app/src/mcp.rs, mcp_http.rs, brain/src/control.rs | Original nine tool names over JSON-RPC stdio and loopback HTTP, authenticated local control with protected current-user/SYSTEM DACL; bridge, body-limit, origin/host and transport tests |
| CLI | app/src/main.rs | Native GUI/run/brain/doctor/models/speech-models/replay/notes/MCP/bench commands; release doctor and fake desktop session passed |
| Provider setup and clipboard | app/src/ui.rs, app/src/clipboard.rs, app/src/theme.rs | Setup tab with provider presets, API key entry with Show/Hide/Paste/Save/Remove, model fetch, Codex status check, connection probe; Ctrl+V, Shift+Insert, explicit Paste and Copy buttons via direct arboard reads; themed palette and sidebar helpers |
| Codex discovery | runtime/src/codex_discovery.rs | Trusted Windows install locations and absolute PATH directories, file ownership/DACL checks, bounded lazy probes; installed CLI startup checked; its configured provider returned HTTP 403 during a text-only request |

## Differences and open obligations

- The new Windows UI is a native replacement. It does not reproduce SwiftUI layout,
  the macOS companion animation, macOS accessibility grants, or macOS login items.
- Saved requests are planner requests bound to an app. Recorded routine plans are
  understood by the brain, but the complete original routine recording/editor UI
  and model-suggested routine workflow are not yet reproduced.
- Native history uses an opt-in JSON store. It does not migrate the original SQLite
  task/run database, reproduce the complete run archive, or expose every original
  benchmark/report/replay option.
- The native planner does not yet reproduce every original task-list scheduling,
  settling/debounce, preference inference, and conversation-recovery behavior.
- A session's input mode is fixed by the app: changing modes requires a new app
  session. MCP HTTP currently supports stateless loopback requests only.
- Automatic native updates and an MSI are not implemented. This deliverable is a
  portable build. The upstream updater is retained only in the archive branch.
- Full model-catalog caching/filtering and the original onboarding model picker
  are not reproduced. Native provider model listing is available from the CLI.
- Network proxy behavior and live session resumption need provider-specific parity
  verification. Current implementation status is recorded by the runtime tests.
- Local addressed-to-agent decisions still use the generic predicate fallback;
  choice splitting differs from Python for underscores and unread-word export
  is absent. The rule fixtures cover 479 target-label and 473 prompt-decision cases.
- Reactivating a completed task still retains prior verification/candidate state.
  Stored outcomes and queued recording titles have regression coverage.
- Windows loopback session tests have intermittently hit error 10053 when run in
  parallel; the serial full suite is the collected release check.
- No whole-application rust-anything gate/app-lift has passed. The generated
  obligations inventory remains open. Per-unit tests do not waive that requirement.

## Validation boundaries

The active branch contains the native Rust implementation, fixtures and Windows
packaging. Historical Python differential suites are preserved in the archive
branch. They are not needed to build or run this application. Tests with real
desktop input remain disabled. No microphone, desktop screenshot, credential
value, or paid provider call was used as a test fixture by this migration.

Exact final commands and results belong in HANDOFF.md after the release build.
