# Port rules

- Entire app in Rust; never label a Python launcher a Rust runtime.
- Preserve original protocol, stop behavior, app binding and secret handling.
- Keep unknown feature parity explicit. Unsupported requests return an error.
- Never substitute a different model/provider to conceal missing support.
- Keep asynchronous work away from the desktop event loop.
- No desktop input tests against unrelated user windows.
- A test that returns early for a missing opt-in is not a tested desktop feature.
- Use exact pinned dependencies, a checked lockfile and --locked builds.
