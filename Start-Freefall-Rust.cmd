@echo off
setlocal
set "FREEFALL_EXE=%~dp0dist/windows-rust/freefall.exe"
if exist "%FREEFALL_EXE%" (
    start "Freefall" "%FREEFALL_EXE%" gui
    exit /b 0
)
echo Build the native Rust application first:
echo powershell -NoProfile -File "%~dp0scripts/build-windows-rust.ps1"
exit /b 1
