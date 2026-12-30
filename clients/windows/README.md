# Windows desktop backend

The `freefall-windows` Rust library supplies the native Windows application
with screen capture, UI Automation, window enumeration, keyboard and mouse
input, background actions, and stop/takeover hooks. The packaged application is
`freefall.exe`, built from `rust/app` by the repository-root Cargo workspace.

## Build and run

Use Windows x64 with the Rust toolchain and Visual Studio C++ build tools listed
in [Windows setup](../../WINDOWS-RUST.md). From the repository root:

```powershell
powershell -NoProfile -File scripts/build-windows-rust.ps1
./dist/windows-rust/freefall.exe gui
```

For an offline check with the simulated desktop:

```powershell
./dist/windows-rust/freefall.exe run --fake --provider fake:demo --text 'Show me a dry run'
```

Keep `DirectML.dll` beside `freefall.exe` when copying the portable package.
Provider settings and credentials are configured through the desktop app; see
[configuration](../../CONFIGURATION.md).

## Source map

| Module | Responsibility |
|---|---|
| `win/capture` | Windows Graphics Capture and frame delivery |
| `win/ax`, `uia` | UI Automation tree reads and element actions |
| `winlist`, `frame` | Process/window binding and capture composition |
| `background` | Window-targeted background actions |
| `keys` | Keyboard and mouse event planning |
| `hooks`, `win/monitor` | Stop and user-takeover monitoring |

## Tests

Run the Windows backend unit tests from the repository root:

```powershell
cargo test --manifest-path clients/Cargo.toml --locked -p freefall-windows --lib -- --test-threads=1
```

The tests use fake inputs and scripted Windows descriptors where practical.
A passing unit suite does not prove capture, accessibility or input behavior
against a running application. [The validation ledger](../../rust/PARITY.md)
separates compiled behavior from checks performed on real devices.

The original low-level `freefall-windows` protocol client and Win32 fixture remain
as developer utilities. Release packaging starts the native desktop application
through `Start-Freefall.cmd`.
