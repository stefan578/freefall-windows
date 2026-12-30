# Native Windows Rust preview

Download `Freefall-Windows-Rust-x64.zip`, extract the complete folder and run
`Start-Freefall.cmd`. Keep `DirectML.dll` beside `freefall.exe`.

The native app includes its Rust planner, voice adapters, GUI and Windows backend.
Python and Swift are not required to run this package. Full speech model weights
are optional verified downloads; they are not bundled.

Start with the simulated desktop and `fake:demo`. It captures nothing and sends no
mouse or keyboard input. Then configure a provider and review the sharing details.

This preview enables native clipboard support in the GUI, including Ctrl+V in
the API key field. Keys saved through Settings use Windows Credential Manager.

Nested TOML configuration supports provider routing, environment overrides,
capture exclusions and session limits. The package includes config.toml and
CONFIGURATION.md, with a NVIDIA vision planner and local decision checks. Run
`freefall.exe --config ./config.toml gui` to load that file, or use the NVIDIA
preset in Settings. The standard launcher uses user configuration discovery.
NVIDIA access requires an API key and is subject to account availability and
service limits. Configuration loading and the application compile were checked
locally; no live NVIDIA request or native clipboard interaction was exercised.

This is an unsigned development preview. Whole-application parity, real desktop
input, physical microphone/audio devices, live provider accounts and full speech
model inference remain unverified. See `rust/PARITY.md` and `rust/HANDOFF.md` in
the source repository for the precise validation boundary.

Port owner: stefan578 (Olivia). AI-assisted implementation: OpenAI Codex (olliE).
Original Freefall authors and MIT license are retained.
