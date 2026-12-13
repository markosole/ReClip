<p align="center">
  <img src="crates/runeshot-ui/assets/reclip.svg" width="72" alt="ReClip logo">
</p>

<h1 align="center">ReClip</h1>

<p align="center">
  <strong>Capture, annotate, and record your screen.</strong><br>
  A native Windows app for screenshots, screen recordings, and the edits you make before sharing them.
</p>

<p align="center">
  <a href="https://reclip.reflect.ba/"><strong>Website</strong></a>
  &nbsp;&middot;&nbsp;
  <a href="https://reclip.reflect.ba/ReClip.exe"><strong>Download for Windows</strong></a>
  &nbsp;&middot;&nbsp;
  <a href="#development"><strong>Development</strong></a>
</p>

<p align="center">
  Windows 10/11 x64 &nbsp;&bull;&nbsp; One 22.5 MiB executable &nbsp;&bull;&nbsp; Works offline
</p>

## From capture to finished screenshot

Press `Ctrl+Alt+S` to bring up the floating capture controls. Select a region, window, display, or the full desktop. Reposition or resize a region before confirming. ReClip copies the screenshot to the clipboard and shows a preview you can click to edit.

Switch to video to record a region, window, or display. Drag the recording status or timer to move the controls on or between displays. When the recording finishes, ReClip copies the MP4 as a file and shows its first frame. Click the preview to play, trim, or save the recording.

In **Settings → Capture**, choose **Show preview**, **Open editor**, or **No feedback** separately for screenshots and recordings. Set the preview duration from 1 to 30 seconds. With multiple monitors, choose **Capture display** or **Primary display** for previews. Clipboard copy and notification sound each have separate switches for screenshots and recordings.

## Highlights

- ✓ **Capture across monitors.** Pick the area you need on a multi-monitor desktop, including displays with different scaling.
- ✓ **Annotate without flattening your edits.** Draw with a pen or highlighter, add arrows, shapes, text, and numbered steps, then reposition or undo them. Crop, rotate, and manage layers in the editor.
- ✓ **Prepare images for sharing.** Use blur or pixelation for visual emphasis, or cover sensitive pixels with opaque redaction in the exported image. Copy to the clipboard or export PNG and JPEG.
- ✓ **Record at 30 or 60 fps.** Save H.264 or HEVC MP4 files, with hardware encoding when supported. Control system sound and microphone input independently.
- ✓ **Review before saving.** Play and trim recordings in ReClip and enable autosave for screenshots or recordings when you want it.
- ✓ **Choose your workspace.** Use the Standard or Expert editor, switch between light and dark themes, and save your preferred pen colors and settings.

### Size, memory, and performance

| ReClip metric | Result |
| --- | --- |
| Standalone x64 download | **22.5 MiB** as a single `ReClip.exe` |
| Tray memory budget | **45 MiB** of private bytes after 30 seconds idle with no document open. |
| 4K annotation processing | **1.19 ms p95** for Pencil and **1.57 ms p95** for brush Eraser, with 500 existing annotations. The tests time pointer dispatch and application frame processing. [Verification suite](verification/README.md#what-the-tests-exercise) |
| Hardware-encoded 1080p recording | A five-minute **60 fps** H.264 run submitted **18,003 frames** with zero late deadlines or encoder drops. The run used GPU capture with both audio inputs muted and recorded a peak private-memory increase of **140.87 MiB**. |

A published Windows 11 benchmark by the Snipping Tool Ultralite project measured **106 MB** of idle private memory for ShareX 21.0.0 and **45 MB** for Greenshot 1.3.323. Median hotkey-to-selection times were **265 ms** and **280 ms**, respectively. The benchmark ran both tools on one PC with three 4K monitors. [Benchmark and methodology](https://github.com/finalpantasy/Snipping-Tool-Ultralite/blob/main/docs/PERFORMANCE.md#comparison-with-sharex-greenshot-and-flameshot)

For distribution, ShareX 22.5.0’s portable x64 ZIP is **222 MiB**, compared with ReClip’s **22.5 MiB** EXE. For recording, ReClip offers **30 or 60 fps**, ShareX documents a **120 fps** limit, and TechSmith documents **up to 60 fps** in Snagit’s Very High mode. Frame-rate settings describe available modes, and actual results depend on the machine and recording workload. [ShareX release assets](https://github.com/ShareX/ShareX/releases/expanded_assets/v22.5.0), [ShareX recording changelog](https://getsharex.com/changelog#v22.0.0), [Snagit frame rates](https://support.techsmith.com/hc/en-us/articles/217552078-Snagit-Video-Frame-Rate)

## Local by default

Capture, annotation, video playback, and export run on your PC. ReClip works offline and requires no account. Images and recordings go to your clipboard or the folders you choose. Screenshot autosave is off by default, while recordings default to saving in `Videos\ReClip`.

## Install

**[Download ReClip.exe](https://reclip.reflect.ba/ReClip.exe)** for **Windows 10 22H2 or Windows 11 (x64)**.

1. Save `ReClip.exe` anywhere on your PC and run it. The standalone build needs no installer or companion DLLs.
2. Press `Ctrl+Alt+S` to start a capture, or open ReClip from the Windows notification area.
3. Before replacing the EXE, use **Quit** in the ReClip tray menu. A running copy of ReClip receives subsequent launches.

## How it works

```text
Global shortcut / tray → ReClip capture controls → Windows capture APIs
                                                   ├─ Screenshot → Rune editor → Clipboard / PNG / JPEG
                                                   └─ Recording → Media Foundation → MP4 preview / trim
```

ReClip draws its interface with Rune and uses Windows capture APIs for screen pixels. Editable annotations stay separate from the captured pixels until export. Recordings use Windows Media Foundation for encoding and WASAPI for microphone and system audio.

## Development

ReClip pins an in-development Rune revision from its fork. The integration guide describes the required Rune behavior, the published patch commits, and how to update the fork and Cargo pin. [Rune integration and patch specification](RUNE_INTEGRATION.md)

### Prerequisites

- [Rustup](https://rustup.rs/) installs the Rust version pinned in [`rust-toolchain.toml`](rust-toolchain.toml).
- Microsoft C++ Build Tools with MSVC and the Windows SDK.
- PowerShell 7.4 or newer for the native verification suite. Building the development MSIX also requires MakeAppx, MakePri, and SignTool from the Windows SDK.

### Run locally

Start the desktop app from the repository root.

```powershell
cargo run --locked -p runeshot-desktop --bin reclip
```

### Quality checks

Run these commands from the repository root.

```powershell
cargo fmt --all --check
cargo test --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
pwsh -NoProfile -STA -File .\verification\run.ps1 -List
```

The native suite covers Windows capture, editor, and recording flows. [Verification guide](verification/README.md)

### Build the standalone release and installer

Run `build-local.bat` from the repository root to build the standalone Windows x64 executable with a statically linked C runtime. The script copies `reclip.exe` to `artifacts\local` and opens that folder.

```powershell
.\build-local.bat
$exe = '.\artifacts\local\reclip.exe'
Get-FileHash -Algorithm SHA256 $exe
```

To package the same build as a signed development MSIX for Windows 11, run `.\build-msix.bat -Executable $exe` from the repository root. The package and its public signing certificate are written to `artifacts\msix`.

For local MSIX testing, import the `.cer` file from the same build into **Local Computer → Trusted People** with administrator rights, then open the MSIX again. If that certificate is missing on the build PC, the build prints the exact import command. This resolves App Installer certificate errors such as `0x800B010A` for the self-signed development package. Use a signing certificate trusted by the target devices for distribution. [Microsoft App Installer certificate guidance](https://learn.microsoft.com/en-us/windows/msix/app-installer/troubleshoot-appinstaller-issues#trusted-certificates)

## Tech stack

- Rust and [Rune](https://github.com/markosole/rune) for the native desktop interface and editor.
- Windows Graphics Capture and Direct3D 11 for screen capture.
- Windows Media Foundation and WASAPI for recording and audio.
- PNG and JPEG export, Windows clipboard delivery, and local settings storage.

## Current scope

ReClip is a Windows desktop app for local screenshot editing and screen recording. Hardware encoding and available audio devices depend on the PC. Windows may show a capture border while recording. The development MSIX targets Windows 11.

---

<p align="center">
  Built by <a href="https://reflect.ba/">Reflect DEV</a>.
</p>
