# Native configuration and model routing

The checked-in [config.toml](config.toml) is a usable nested configuration with a
NVIDIA vision planner, deterministic local decider and local Whisper endpoint.
It contains no API key values. NVIDIA and the local speech server need setup
before real use. The application still starts without capture or input.

## Use the project configuration

From PowerShell in the extracted portable folder:

```powershell
$env:NVIDIA_API_KEY = Read-Host 'NVIDIA API key' -MaskInput
./freefall.exe --config ./config.toml doctor
./freefall.exe --config ./config.toml gui
```

`-MaskInput` requires PowerShell 7. On Windows PowerShell 5.1, save the `nvidia`
key through Settings instead. The app stores that value in Windows Credential
Manager. Never put a raw key in the TOML file or a command committed to Git.

The configuration sets `dry_run = false` as requested. The GUI still starts in
Dry run with a simulated desktop. Choose a real mode and target explicitly; Drive
also needs its separate input approval. To force rehearsal regardless of the
selected input mode, set `[general].dry_run = true` or pass `--dry-run`.

## Discovery and precedence

On Windows the default file is `%APPDATA%/Freefall/config.toml`. The original
`%USERPROFILE%/.config/freefall/config.toml` is a legacy fallback. `FREEFALL_CONFIG`
or `--config PATH` selects a file explicitly. A missing explicit file is an error;
an absent default uses typed defaults.

Precedence is defaults, file, compatible `FREEFALL_*` overrides, `APP_*` overrides,
then explicit CLI values. These new overrides are supported:

```powershell
$env:APP_PLANNER_SPEC = 'ollama:qwen3-vl:4b-instruct'
$env:APP_DECIDER_SPEC = 'local'
$env:APP_DRY_RUN = 'true'
```

Model specifications split on their first colon. The Ollama model above remains
`qwen3-vl:4b-instruct`. A provider must be registered. Additional registered
providers use the OpenAI-compatible chat endpoint; Anthropic uses Messages
headers and payloads, and the existing Gemini/Codex adapters remain available.
Use a vision-capable model for a planner or a decider that receives screenshots.

## NVIDIA model access

The configured API base is `https://integrate.api.nvidia.com/v1`. The verified
vision model is `nvidia/nemotron-3.5-super-vl-120b-a12b`. Its official Build page
lists text/image/video input and an available free endpoint for prototyping.
This does not mean unlimited access. Account eligibility, quotas and NVIDIA's
evaluation terms apply. Availability can change; `freefall.exe models` queries
the configured endpoint. No live NVIDIA request was made during this change.

Sources: [model page](https://build.nvidia.com/nvidia/nemotron-3.5-super-vl-120b-a12b),
[official example](https://build.nvidia.com/nvidia/nemotron-3.5-super-vl-120b-a12b/build),
[catalog terms](https://build.nvidia.com/api-catalog-terms).

## Provider settings

Settings has a provider registry editor for the name, base URL, key environment
variable and required-key flag. Apply the provider, then Save settings. Values
are validated before replacing the current configuration. API keys resolve at
request time, so changing an environment key before launch does not require
editing TOML. `require_key = false` sends no Authorization header.

`[decider].enabled = false` disables model-based decisions while deterministic
command checks remain active. `[general]` controls turn, session-time and token
budgets. `[capture]` controls JPEG encoding, retained frame history and windows
hidden by process name or title. Hidden application rules remove matching
accessibility text and mask matching window pixels before JPEG transmission.

`[stt].local_url` selects a loopback Whisper-compatible server.
`end_of_speech_pause_ms` configures endpointing for supported Live voice sessions;
the push-to-talk recording button remains an explicit start/finish control.
