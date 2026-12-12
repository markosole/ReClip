@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0" || exit /b 1

if defined CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS (
    set "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=%CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS% -C target-feature=+crt-static"
) else (
    set "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-C target-feature=+crt-static"
)
cargo build --locked --release --target x86_64-pc-windows-msvc --target-dir target -p runeshot-desktop --bin reclip
if errorlevel 1 goto :done

set "RECLIP_LOCAL_OUTPUT=%~dp0artifacts\local"
if not exist "%RECLIP_LOCAL_OUTPUT%\." mkdir "%RECLIP_LOCAL_OUTPUT%"
if errorlevel 1 goto :done
copy /y "target\x86_64-pc-windows-msvc\release\reclip.exe" "%RECLIP_LOCAL_OUTPUT%\reclip.exe" >nul
if errorlevel 1 goto :done

echo Standalone executable: "%RECLIP_LOCAL_OUTPUT%\reclip.exe"
powershell.exe -NoProfile -Command "Invoke-Item -LiteralPath $env:RECLIP_LOCAL_OUTPUT -ErrorAction Stop"

:done
set "RECLIP_LOCAL_EXIT=%errorlevel%"
popd
exit /b %RECLIP_LOCAL_EXIT%
