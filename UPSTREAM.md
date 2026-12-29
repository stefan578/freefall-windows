# Source provenance

This repository contains Olivia's native Rust Windows migration of
[walidboulanouar/freefall](https://github.com/walidboulanouar/freefall).

- Upstream baseline: `07f946267b24154658c5506bef07ae13e83a074e`.
- Original license: MIT; retained in [LICENSE](LICENSE).
- Port credits: [CONTRIBUTORS.md](CONTRIBUTORS.md).
- Implemented behavior and open work: [rust/PARITY.md](rust/PARITY.md).

The native application is built from `rust/` and runs without Python or Swift.
The original source is retained as reference. The Windows build workflow imports
the exact upstream baseline and its Git history before building this port.
Original upstream workflows are retained under `.github/upstream-workflows/`;
the active workflow builds the native Windows Rust application.

This is a work-in-progress migration. Build success does not establish complete
behavioral equivalence with the original application.
