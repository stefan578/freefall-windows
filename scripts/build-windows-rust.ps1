[CmdletBinding()]
param([switch]$DebugBuild, [switch]$SkipTests, [string]$OutputDirectory)
$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $repoRoot "Cargo.toml"
$targetDirectory = Join-Path $repoRoot "rust/target"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "Install Rust for x86_64-pc-windows-msvc and the Visual Studio C++ build tools." }
if ($PSVersionTable.PSEdition -eq "Core" -and -not $IsWindows) { throw "This package is built on Windows." }
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $repoRoot "dist/windows-rust" }
$OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory)
if (-not $SkipTests) {
    & cargo test --manifest-path $manifest --target-dir $targetDirectory --locked --workspace -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw "Rust tests failed." }
}
$buildArgs = @("build", "--manifest-path", $manifest, "--target-dir", $targetDirectory, "--locked", "-p", "freefall-app", "--bin", "freefall")
$profile = "debug"
if (-not $DebugBuild) { $buildArgs += "--release"; $profile = "release" }
& cargo @buildArgs
if ($LASTEXITCODE -ne 0) { throw "Rust build failed." }
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$binary = Join-Path $targetDirectory "$profile/freefall.exe"
Copy-Item -LiteralPath $binary -Destination (Join-Path $OutputDirectory "freefall.exe") -Force
$runtimeDirectory = Split-Path -Parent $binary
Get-ChildItem -LiteralPath $runtimeDirectory -Filter "*.dll" -File | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $OutputDirectory $_.Name) -Force
}
Copy-Item -LiteralPath (Join-Path $repoRoot "LICENSE") -Destination (Join-Path $OutputDirectory "LICENSE") -Force
Copy-Item -LiteralPath (Join-Path $repoRoot "rust/runtime/assets/speech/LICENSE.onnx-asr") -Destination (Join-Path $OutputDirectory "LICENSE.onnx-asr") -Force
$noticeDirectory = Join-Path $OutputDirectory "licenses"
New-Item -ItemType Directory -Force -Path $noticeDirectory | Out-Null
Get-ChildItem -LiteralPath (Join-Path $repoRoot "rust/runtime/assets/speech") -File | Where-Object { $_.Extension -ne ".onnx" } | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $noticeDirectory $_.Name) -Force
}
Copy-Item -LiteralPath (Join-Path $repoRoot "WINDOWS-RUST.md") -Destination (Join-Path $OutputDirectory "README.md") -Force
Copy-Item -LiteralPath (Join-Path $repoRoot "config.toml") -Destination (Join-Path $OutputDirectory "config.toml") -Force
Copy-Item -LiteralPath (Join-Path $repoRoot "CONFIGURATION.md") -Destination (Join-Path $OutputDirectory "CONFIGURATION.md") -Force
Copy-Item -LiteralPath (Join-Path $repoRoot "CONTRIBUTORS.md") -Destination (Join-Path $OutputDirectory "CONTRIBUTORS.md") -Force
Copy-Item -LiteralPath (Join-Path $repoRoot "CONTRIBUTIONS.md") -Destination (Join-Path $OutputDirectory "CONTRIBUTIONS.md") -Force
$launcher = @('@echo off', 'start "Freefall" "%~dp0freefall.exe" gui', '') -join [Environment]::NewLine
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory "Start-Freefall.cmd"), $launcher, [System.Text.Encoding]::ASCII)
$packageHashes = Get-ChildItem -LiteralPath $OutputDirectory -File | Where-Object { $_.Name -ne "SHA256SUMS" } | Sort-Object Name | ForEach-Object {
    $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $($_.Name)"
}
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory "SHA256SUMS"), ($packageHashes -join [Environment]::NewLine) + [Environment]::NewLine, [System.Text.Encoding]::ASCII)
Write-Output "Built native Rust package: $OutputDirectory"
