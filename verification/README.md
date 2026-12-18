# ReClip verification suite

Run these commands from the ReClip repository root in an unlocked Windows desktop session.
Use PowerShell 7.4 or later on Windows. The runner builds the optimized desktop app from
the current checkout by default. It uses `target/verification` for that build.

```powershell
pwsh -NoProfile -STA -File .\verification\run.ps1 -List
pwsh -NoProfile -STA -File .\verification\run.ps1
pwsh -NoProfile -STA -File .\verification\run.ps1 -Tests 'resize,hover'
pwsh -NoProfile -STA -File .\verification\run.ps1 -Tests annotations
pwsh -NoProfile -STA -File .\verification\run.ps1 -Tests 'screenshot,recording'
pwsh -NoProfile -STA -File .\verification\run.ps1 -Tests workspace
```

The default selection is `all`. Use a comma-separated list for a subset. The runner executes
the selected cases serially. An unsuccessful or blocked case produces exit code 1 and its own
result in the run summary.

## Build or reuse a release

The pinned Rust toolchain is in [rust-toolchain.toml](../rust-toolchain.toml). Install Rustup and
the Windows MSVC C++ build tools. The recording case also needs `ffmpeg.exe` and `ffprobe.exe`
on PATH, plus Windows Graphics Capture and a working H.264 Media Foundation encoder. The native
cases need an unlocked desktop with enough space for an 1152 × 860 editor and its window frame.
Keep the mouse and keyboard idle during the run. The window-launch, capture, and recording
paths use the app's `--verification-session --verification-keep-running` support. The screenshot
and recording cases also require the verification output protocol in the current checkout.
The runner waits for the app to confirm its output directory before issuing a save or recording
command. Recording requires the Settings controls for default audio.

To build separately, run this from the repository root.

```powershell
cargo build --locked --release -p runeshot-desktop --target-dir target/verification
pwsh -NoProfile -STA -File .\verification\run.ps1 -Tests 'resize,hover' -Executable .\target\verification\release\reclip.exe
```

`-Executable` uses that exact file for native checks and skips the release build. The
`workspace` case always tests the source checkout from which you run the suite. Leave
`-Executable` unset when you want a fresh release build from the current source.

## What the tests exercise

| Case | What it checks |
| --- | --- |
| `workspace` | Runs `cargo test --locked --workspace --all-targets`. Covers deterministic domain, editor, selection, layout, accessibility, preferences, rendering, export, and recording tests in the crates. |
| `launchersettings` | Opens Settings directly from the tray on first launch, checks the compact launcher and in-app Settings sizes and focus, then closes and reopens the launcher. |
| `resize` | Drags the real window bottom and right edges to shrink and grow it. Requires multiple intermediate sizes and the expected final client size. Checks moving and settled edge pixels and the status bar. When Rune logs frames, requires zero frames during one settled idle second. |
| `hover` | Uses accessible toolbar button bounds to measure visible updates across three controls before resize and immediately after four horizontal and vertical drags. The budget is 125 ms per control by default. |
| `screenshot` | Captures a suite-owned window on a secondary display when available. Checks both preview display choices, clipboard PNG, dismissal, a two-second timeout, editor opening, and autosave in No feedback mode. |
| `recording` | Records a suite-owned animated window, drags the controls, and verifies pause exclusion, motion, and silent audio. Checks the file clipboard and first-frame preview on the original recording display, opens the video editor, and exercises No feedback mode. |
| `editor` | Selects the Open editor capture setting and opens a screenshot directly in the editor. Exercises Zoom in, Fit, and the Layers inspector through native Windows UI Automation. |
| `annotations` | Draws and partially erases a mark. Compares saved pixels through Undo and Redo. Exercises the palette, preferences after restart, and PNG/JPEG export. |
| `canvaslatency` and `canvaslatency4k` | Replay 120 Hz Pen and Eraser input, profile the native editor and time Undo and Redo against observed canvas colors. The 4K case opens 500 editable strokes. |
| `erasercursor` | Reads the Windows cursor bitmap, hotspot and target highlight while Ctrl is pressed and released. The fixture needs foreground ownership and the physical pointer over its window. |

`-HoverBudgetMs` and `-BlackBandBudgetMs` override the 125 ms hover and 150 ms sustained
black-edge thresholds for hardware characterization. Record any override with the results.
The normal suite exercises the staged resize path using sampled desktop pixels. Use a compositor
recording or ETW trace to measure artifacts shorter than the sampling interval.
[Rune resize and frame pacing requirements](../RUNE_INTEGRATION.md#required-rune-behavior)

## Results and isolation

Each run writes a new directory under `artifacts/verification/`. Set `-OutputDirectory` to
choose another parent. Start with `summary.json`, which records the executable path and SHA-256,
each case's pass/fail/blocked result, metrics, and evidence directory. The per-case folders hold
app or Cargo logs, Rune frame traces where the app emits them, UI Automation trees, and the
published PNG and MP4. Fixtures use their own app processes and windows. The output protocol
routes test publications to the case directory while Windows services use the real profile.

If capture flow closes the process when the selector opens, check that the chosen release
understands the keep-running flag. If a button probe loses focus, close any overlay covering the
test window and retry while leaving the pointer idle. Use the error and the saved UI Automation
tree to distinguish a moved control from a rendering regression.

## Extend the suite

The `annotations` case opens a generated image in the production document window and draws a horizontal stroke immediately with the default Pen. It saves five PNGs and compares decoded pixels after cutting the middle with Eraser. It checks both surviving ends and the exact Undo and Redo results. The case then restores the mark, exports PNG and JPEG through the native file picker, verifies both formats and dimensions, compares the exported PNG with the saved revision and exercises Cancel. It also adds a custom color in Settings, selects that color and a different width, reopens the app using the same isolated profile and measures both on a fresh stroke. All outputs stay in the verification run directory. Run the separate `screenshot` case to verify Windows Graphics Capture.

For an offscreen editor screenshot, run the following from the repository root. The script chooses Red in Style and draws a four-segment stroke with pointer events.

```powershell
cargo run -p runeshot-ui -- --scene ink-fixture --size 1280x800 --scale 1 --theme dark --script verification/annotation-stroke.json --snap target/annotation-stroke.png
```

To check the displayed pixels immediately after a stroke, Undo and Redo, build the UI binary and run the frame comparison from the repository root. It captures the next GPU frame after each action and compares the screenshot area. The PNGs, input scripts, executable hash and comparison results are saved in `target/history-frames/`.

```powershell
cargo build -p runeshot-ui --bin runeshot-ui
./verification/CanvasHistoryFrames.ps1
```

1. Add an assertion for the behavior. Use an existing Rust test module for state, geometry,
   export, or deterministic input. Add a case function in [Cases.ps1](Cases.ps1) for behavior
   that needs the actual desktop executable.
2. Add its name and description to the catalog in [run.ps1](run.ps1) and route it through
   `Invoke-DesktopCase`. Add a fixture only when the case needs one. Keep activation and input
   scoped to the launched process and output scoped to the case directory.
3. Validate the positive case and a failure. If a known regression build exists, use
   `-Executable` to show the new assertion detects it. Run the case alone, then run it with
   adjacent cases to check cleanup and independent starting state.
4. Add the case to the table above with any hardware, access, or timing requirements.

## Recording audio

On an unlocked Windows desktop with a stereo output and FFmpeg on PATH, this test generates an
MP4 with a different tone in each channel, drives Play and Mute in the real preview, and checks
both playback channels through WASAPI. Keep other audio paused while it runs.

```powershell
pwsh -NoProfile -STA -File .\verification\preview-audio.ps1
```

To test a connected microphone, run this from the repository root and speak into the selected input during
the three-second test. Only aggregate levels and frame counts are reported. Omit
`RUNESHOT_TEST_MICROPHONE` to use the Windows default.

```powershell
$env:RUNESHOT_TEST_MICROPHONE = 'HD Pro Webcam'
cargo test --locked -p runeshot-platform-windows native_selected_microphone -- --ignored --nocapture
```
