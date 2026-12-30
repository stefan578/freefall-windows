# Freefall Windows security

This policy applies to stefan578/freefall-windows and its native Rust Windows
application. The original upstream project's policies and downloads remain with
that project.

## Reporting

Use this repository's Security tab and private vulnerability reporting when it is
available. If private reporting is unavailable, open an issue requesting a private
contact without posting credentials, exploit details or personal data.

## Download source

Windows packages for this port are published at:

https://github.com/stefan578/freefall-windows/releases

The Windows workflow produces Freefall-Windows-Rust-x64.zip and SHA256SUMS after
its build and checks pass. Compare the ZIP's SHA-256 with SHA256SUMS. These are
unsigned development builds; a matching checksum is not a code-signing claim.

## Implemented boundaries

- Dry run disables OS mouse and keyboard injection. Session turn and time limits
  bound agent execution.
- Real sharing displays its destination before acceptance. Drive requires a
  separate control approval. Stop and Esc twice end an active UI session.
- Configured hidden application rules filter accessibility text and mask matching
  window pixels before transmission. Review the selected app and capture area.
- API keys resolve at request time from the named environment variable or Windows
  Credential Manager. The TOML serializer stores settings, not credential values.
- Local MCP control uses an authenticated session descriptor protected for the
  current Windows user and SYSTEM. It uses the app's active sharing session.
- The Codex adapter checks its executable path and disables unrelated CLI tools
  before starting a Freefall model turn. It uses the CLI's configured provider.

Provider requests can send task text, accessibility context and screenshots to
the selected service. Live voice uses its separately configured realtime service.
Keep optional history, task requests and diagnostic logs private. A secret typed
into a task request can remain part of that request.

## Validation limits

Automated tests cover protocol behavior, guardrails and redaction, with release
compilation and offline smoke checks. Complete feature parity, real desktop input,
physical audio devices, full speech inference and successful real provider calls
remain unverified. See rust/HANDOFF.md and rust/PARITY.md. Claims from the archived
macOS implementation are not Windows validation evidence.
