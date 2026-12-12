# Rune integration and patch specification

ReClip uses Rune's in-development GPU UI framework for its desktop windows, editor, and capture overlays. Cargo fetches source from the ReClip-maintained Rune fork. The current pin is commit `f544ab29b63ecbbfd55a43618bad896de1714012` on the fork branch `codex/windows-staged-resize-upstream`. It merges upstream Rune `dev` at `0748324a` with the Windows patch branch at `a54afa02`. [Published Rune fork branch](https://github.com/markosole/rune/tree/codex/windows-staged-resize-upstream)

The [workspace manifest](Cargo.toml) pins the `rune` dependency with the `frame-profile` feature and sets the workspace's `[patch.crates-io]` overrides. Cargo reads these overrides from the consuming workspace. Keep Rune and all required overrides on the same Git URL and full commit ID. A normal ReClip build fetches the published fork through Cargo. Commit the [Cargo lockfile](Cargo.lock) with every pin update.

## Required Rune behavior

| Requirement | Implementation and reference commits |
| --- | --- |
| **Present a matching frame during Windows live resize.** On eligible native-title-bar windows, prepare a GPU frame during `WM_WINDOWPOSCHANGING`. Present it when the `WM_SIZE` event, actual client size, and DPI match. Reconcile to committed bounds when a proposal is superseded, abandoned, or ineligible. | Vendored winit supplies resize proposal and gesture-end events. Rune's `ResizeStage` prepares and confirms the drawable. Vendored wgpu-hal applies a one-shot DX12 present mode that lets the compositor skip intermediate frames. Preserve normal presentation and the committed-size fallback. [Resize trace and synchronization base](https://github.com/markosole/rune/compare/1ef6fc20...32a47878), [staged resize series](https://github.com/markosole/rune/compare/32a47878...f6faf3e9) |
| **Keep hover responsive after repeated resize.** Claim a DXGI frame-latency permit for ordinary draws, including the first after reconfiguration. A permit belongs to the active surface configuration and waitable handle. An obsolete wake must leave the current wait intact. | Rune's Windows frame slot tracks claim and wait state. Startup and synchronous resize can proceed in the native message when no permit is ready. This fix applies to the staged and committed-size resize paths. [Hover probe and frame-latency fix](https://github.com/markosole/rune/compare/62115aa6...a54afa02) |
| **Let idle windows settle after a live-only update.** A visible `Tx::live_only` frame without live subscribers consumes its pending wake while preserving newly published work. | The runtime's live latch and tests cover source-less wake handling. [Runtime fix and regression test](https://github.com/markosole/rune/compare/f6faf3e9...62115aa6) |
| **Preserve accessibility orientation and Windows system text scale.** Keep orientation available to accessibility nodes and propagate text-scale changes to layout. | These changes are part of the carried patch series. Check for equivalent upstream behavior when changing the pin. [Orientation](https://github.com/markosole/rune/commit/31f0ae77), [system text scale](https://github.com/markosole/rune/commit/f8fc1b8d) |

## Update and publish the fork

Use a checkout of `markosole/rune` with `origin` pointing to the fork and `upstream` to `anomalyco/rune`. Add the upstream remote once when setting up the clone.

```powershell
git clone https://github.com/markosole/rune.git
Set-Location rune
git remote add upstream https://github.com/anomalyco/rune.git
git fetch upstream --tags
git fetch origin
git switch -c reclip/rune-next upstream/dev
```

1. Compare the candidate upstream revision with the [published patch series](https://github.com/markosole/rune/compare/1ef6fc20...a54afa02). Inspect equivalent fixes even when their commit IDs differ. Apply missing changes in order with `git cherry-pick -x` or port them to the new APIs. Keep Rune's staging code paired with the winit events and wgpu-hal present mode. Update the matching files under `vendor/` and their `.patch` files together.
2. In the Rune clone, run `cargo test --locked -p rune --lib` and build the native regression probe with `cargo build --locked -p rune --release --features frame-profile --example windows_live_resize`. Exercise native edge drags and consecutive hovers on Windows.
3. Publish the tested Rune branch with `git push -u origin HEAD` from the Rune clone. Confirm the full SHA reported by `git rev-parse HEAD` matches `git ls-remote origin refs/heads/reclip/rune-next`. Keep published pins reachable from a fork ref so existing ReClip revisions remain buildable.
4. In ReClip, set `rune` and the candidate Rune revision's required `[patch.crates-io]` entries to the published SHA. Read the candidate's root `Cargo.toml` for the patch list, which can change. Run `cargo check --workspace` from the ReClip repository root to refresh the lockfile, review the diff, and check the resolved sources with `cargo metadata --locked --format-version 1`. Every Rune Git source should resolve to the selected SHA.
5. From the ReClip repository root, run `cargo test --locked --workspace --all-targets` and `pwsh -NoProfile -STA -File .\verification\run.ps1 -Tests 'resize,hover'` on an unlocked Windows desktop. Confirm the window settles after repeated width and height drags and that consecutive hovers stay within the suite budget. Repeat with `RUNE_WIN32_DISABLE_STAGED_RESIZE=1` for the committed-size fallback and restore the environment afterward. [Desktop verification instructions](verification/README.md)

Use the same checks to evaluate a future upstream revision that supplies all required behavior. Follow Rune's contribution instructions when proposing fixes upstream. [Rune upstream and contribution instructions](https://github.com/anomalyco/rune#contributing)
