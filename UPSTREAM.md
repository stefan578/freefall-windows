# Source provenance

Freefall Windows is Olivia's native Rust Windows migration of
[walidboulanouar/freefall](https://github.com/walidboulanouar/freefall).

- Upstream baseline: 07f946267b24154658c5506bef07ae13e83a074e.
- Original MIT license: retained unchanged in [LICENSE](LICENSE).
- Port collaborators: [CONTRIBUTORS.md](CONTRIBUTORS.md).
- Behavior and unresolved work: [rust/PARITY.md](rust/PARITY.md).

## Active Windows source

The root Cargo.toml and Cargo.lock define the native application workspace.
Application crates live under rust/ and share Rust components under clients/.
The native executable does not start Python or Swift.

## Preserved original source

The complete pre-cleanup source tree and commit history are retained on
[archive/macos-upstream-and-history](https://github.com/stefan578/freefall-windows/tree/archive/macos-upstream-and-history)
at be0eabbd6850b72194a301f1556b9006d0bc7b6c. That reference includes the original
macOS/Python source, upstream documentation, workflows and historical authors.
The original baseline remains in the repository's Git history as well.

Legacy platform code is outside the active main-branch source tree. The Windows
build workflow builds the native project; it does not re-import archived sources.
Moving reference files does not transfer authorship or establish feature parity.
