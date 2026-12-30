# Windows Rust support libraries

The native Windows application uses these Rust libraries for desktop access,
protocol messages, command parsing and policy checks. The runnable desktop app
is `freefall.exe`, built from `rust/app` through the repository-root workspace.

| Crate | Purpose |
|---|---|
| `core` | Sessions, consent state, command handling, privacy filters and fake backends |
| `windows` | Windows capture, UI Automation, window identity and input backends |
| `protocol` | Versioned messages shared by the application and native brain |
| `brain/gate` | Command policy checks |
| `brain/lines` | Command grammar and input plans |
| `brain/pycompat` | Unicode and regular-expression compatibility tables implemented in Rust |

## Run the Windows application

From the repository root on Windows x64:

```powershell
cargo run --locked -p freefall-app --bin freefall -- gui
```

Build the portable Windows package:

```powershell
powershell -NoProfile -File scripts/build-windows-rust.ps1
./dist/windows-rust/freefall.exe doctor
./dist/windows-rust/freefall.exe run --fake --provider fake:demo --text 'Show me a dry run'
```

The package includes the executable, its runtime DLL, configuration examples
and notices. See [Windows setup](../WINDOWS-RUST.md) and
[model configuration](../CONFIGURATION.md).

## Test these libraries

This directory has its own Cargo workspace and lockfile. From the repository root:

```powershell
cargo test --manifest-path clients/Cargo.toml --locked --workspace -- --test-threads=1
```

The retained tests cover Rust policy, command and protocol behavior, fake desktop
sessions, and Windows backend logic. They do not establish real desktop behavior
on every Windows build. The native application has its own tests in the root
workspace; [the validation ledger](../rust/PARITY.md) records the remaining checks.

Original source and attribution are documented in [UPSTREAM.md](../UPSTREAM.md).
