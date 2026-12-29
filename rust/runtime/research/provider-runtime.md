# Runtime provider research

Reference checkout: walidboulanouar/freefall, commit
07f946267b24154658c5506bef07ae13e83a074e, inspected December 29, 2026.

## Primary implementation sources

- src/freefall/providers/openai_responses.py: Responses SSE, store=false,
  max_output_tokens, distinct output-message boundaries, terminal-event handling.
- src/freefall/providers/anthropic.py: Messages SSE, anthropic-version
  2023-06-01, image blocks before text, Claude thinking token headroom.
- src/freefall/providers/gemini.py: streamGenerateContent, model-dependent
  temperature/thinking settings, thinking headroom and one HTTP-400 retry.
- src/freefall/providers/gemini_computer_use.py: ENVIRONMENT_DESKTOP,
  normalized 0..999 coordinates, action translation, blocked and unconfirmed
  actions produce explanatory text instead of input commands.
- src/freefall/providers/openai_compatible.py, openrouter.py, deepseek.py,
  vercel.py: Chat Completions, model payload differences, mandatory-reasoning retry.
- src/freefall/providers/chatgpt.py: local Codex app-server JSON-RPC,
  read-only ephemeral threads, disabled features/MCP, dynamic freefall_commands,
  duplicate call suppression, turn interruption and subprocess cleanup.
- src/freefall/audio/stt.py: PCM16 WAV upload, OpenAI-compatible
  transcription, Gemini inline audio, local Whisper loopback restriction.
- src/freefall/live/openai.py, live/gemini.py, live/qwen.py,
  providers/gemini_live.py: persistent WebSocket setup, input/output audio,
  frame cadence, tool call/result messages and voice transcripts.
- src/freefall/live/interactions.py: Interactions create/connect, continuous
  100 ms silent PCM keepalive, transcript source tracking, full duplex barge-in,
  function results and reconnecting to the same interaction.
- src/freefall/decide/{openai_decisions,gemini_decisions,jev,liquid,nemotron,
  structured,split}.py: dedicated decision request bodies and strict answer
  validation. Liquid step_done retains the three-question blocked-screen veto.
- src/freefall/audio/local_speech.py: exact four-model file catalog, revisions,
  byte sizes and SHA-256 digests; float Canary encoder plus int8 decoder.
- onnx-asr 0.13.0 wheel, SHA-256
  086b6b8caf6986e23d80a992dec4066e4427df315345a0bb0f342002861141cd:
  bundled nemo128/whisper80/whisper128 ONNX preprocessors and MIT license.
- onnx-asr v0.13.0 src/onnx_asr/{asr.py,models/nemo.py,models/whisper.py}:
  NeMo TDT time advancement and recurrent state, Canary AED prompt/cache,
  Whisper merged decoder cache, language detection and byte vocabulary.

External primary references consulted:

- https://developers.openai.com/api/docs/guides/streaming-responses
- https://developers.openai.com/codex/app-server
- https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credreadw
- https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew
- https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw
- https://docs.rs/reqwest/0.13.6/reqwest/blocking/struct.ClientBuilder.html
- tungstenite 0.30.0 crate source: TLS handshake, nonblocking socket handling,
  WebSocketConfig and message buffers.
- ort 2.0.0-rc.15 and ort-sys 2.0.0-rc.15 crate source: CPU sessions, dynamic
  tensor shapes, RunOptions termination, native distribution linkage.
- https://github.com/microsoft/onnxruntime/tree/v1.31.0: runtime MIT license
  and ThirdPartyNotices.txt retained with the package.
- Microsoft.AI.DirectML 1.15.4 official NuGet: matching DirectML 1.15.4 DLL
  redistribution licenses and third-party notices retained with the package.

## Runtime guarantees

The runtime starts no Python interpreter. Credentials live only in memory,
the process environment, or Windows Credential Manager. Config serialization
omits in-memory keys. Config Debug output redacts keys and omits arbitrary
extra values. Provider redirects are disabled, so authorization headers cannot
follow a provider HTTP redirect to another host. Public immutable model
downloads follow at most ten HTTPS redirects and send no provider credentials.
HTTP base URLs require loopback unless the
user explicitly enables cleartext. Request cancellation stops callbacks
within one 40 ms receive interval; the HTTP worker then ends on I/O completion
or the configured timeout. In-flight cancelled requests may still be billed.

Tests use local HTTP/WebSocket fixtures and synthetic audio. No real provider
credentials, real screen captures, or input injection are used by runtime tests.

On-device speech uses native ONNX Runtime 1.31 CPU sessions. The build links
onnxruntime.lib statically and requires the copied DirectML.dll beside the
Windows executable because the upstream Windows native distribution includes
DirectML. The application does not enable a DirectML execution provider.
The three small preprocessors are embedded. Model weights download only after
an explicit install action; every input file is SHA-256 verified before model
load. Cancellation terminates active inference via native RunOptions.

The native tests execute the bundled preprocessors with synthetic PCM and
check feature shapes. They do not execute the full Parakeet/Canary/Whisper
encoder/decoder weights: no large model weights were downloaded for this
checkpoint. Decoder compatibility therefore still needs an installed-model
transcription check before being called verified.

## Tracked differences requiring parity work

- Config defaults choose the offline demo and local decider for the first run.
  The original defaults choose hosted OpenRouter/OpenAI models.
- Realtime WebSocket proxy negotiation is pending. HTTP request proxy behavior
  follows reqwest. Provider selection never silently changes the company.
- Standalone local decision score/addressed classification is deliberately
  conservative rather than a complete port of the reference local heuristics.
  The brain's action gate owns its separate Unicode-aware offline floor.
  Local step_done returns no probability, preserving unverified completion.
- Provider usage, token cost aggregation, and detailed spend accounting are
  not yet surfaced by the runtime completion/decision/realtime interfaces.
- Public provider accounts/model availability and the full installed speech
  model decoders have not been exercised against real user data.

Gemini 3.5/3.6 patch-grid correction, Interactions frame edge limits, Interactions
same-ID resumption, and Bidi latest-handle session resumption now have native
fixture coverage. Tool IDs remain deduplicated across reconnects. Automatic
Codex executable discovery, execution-alias resolution and Windows ACL checks
were added in the parallel Windows platform work, with synthetic policy tests.

These items are unfinished work, not waived obligations or claims of complete
application parity. Unit/fixture success proves the exercised protocol paths
only; provider access and model compatibility still require authorized live
verification with the user's chosen account and model.
