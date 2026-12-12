#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

target=x86_64-pc-windows-msvc
rustflags=${CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS:-}
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="${rustflags:+$rustflags }-C target-feature=+crt-static" \
    cargo build --locked --release --target "$target" --target-dir target \
    -p runeshot-desktop --bin reclip

output_dir="target/$target/release"
printf 'Standalone executable: %s/%s/reclip.exe\n' "$(pwd)" "$output_dir"
cd -- "$output_dir"
powershell.exe -NoProfile -Command 'Invoke-Item -LiteralPath (Get-Location).Path -ErrorAction Stop'
