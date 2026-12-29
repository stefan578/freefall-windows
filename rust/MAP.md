# Native Rust Windows migration

Source: walidboulanouar/freefall at 07f946267b24154658c5506bef07ae13e83a074e.
Target: Windows x64, standalone Rust runtime, no Python or Swift execution.
User explicitly selected entire app in Rust. Existing source remains reference.

## Claims and units

| Unit | State | Owner | Paths | Evidence required |
|---|---|---|---|---|
| Existing capture, UI Automation, input, protocol | verified baseline | windows_client | clients/windows, clients/core | cargo tests and Windows checks |
| Config, credentials, planner providers | implemented, fixture-tested | runtime | rust/runtime | HTTP fixtures, local decision corpus, config and credential tests |
| Brain, planner, gate, wire sessions | implemented, fixture-tested | brain | rust/brain | loopback end-to-end, cancellation, ACK and queue tests |
| Native desktop session controller | implemented, fixture-tested | desktop | rust/desktop, clients/core/src/session.rs | fake transport/controller tests |
| Windows desktop UI, voice, history, routines, CLI | implemented, hardware unverified | app | rust/app | native tests, headless rendering, release fake-session smoke |
| Portable distribution and source build | build script implemented | packaging | scripts, WINDOWS-RUST.md | native executable, runtime DLL, notices and hashes |
| Realtime transports and parity obligations | wire fixtures pass; full parity open | shared | rust/runtime, rust/brain | real account/hardware checks remain |

No unit is called a complete whole-app port until all obligations have been checked.
See DECISIONS.md for architecture decisions and HANDOFF.md for current verification.
