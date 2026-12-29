# Architecture decisions

## ADR-001: Entire native Rust application
Status: accepted by user, 2026-12-29.
Decision: replace both the Python brain and Swift UI in the Windows deliverable.
No Python process or Python interpreter is part of the native runtime.
Original source remains an MIT-licensed behavior reference.

## ADR-002: Reuse the verified Rust OS boundary
Status: selected within the authorized port.
Decision: use existing clients/windows, clients/core, protocol, gate and lines.
Keep private app binding, owner proof, dry run, command acknowledgments, takeover,
and input-release semantics. The GUI provides explicit Drive and confirmation flow.

## ADR-003: Native GUI and local brain
Status: selected within the authorized port.
Decision: eframe/egui desktop UI; Rust brain on a randomly assigned loopback port,
with a fresh owner token, capture and provider work on worker threads.
Existing Python configuration and protocol remain compatibility references.

## ADR-004: Evidence and checkpoints
Status: selected within the authorized port.
Decision: use the supplied rust-anything migration guidance. Compile and test
every unit, run offline integration cases and retain an explicit parity ledger.
No unverified feature or skipped desktop test is reported as working.
Live provider tests need configured credentials; recorded fixtures do not prove
current model access. No credentials are written into configuration or reports.
