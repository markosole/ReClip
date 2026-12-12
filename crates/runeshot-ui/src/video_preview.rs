//! Rune playback surface and recording timeline controls.

use std::fmt;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use rune::tok::type_;
use rune::{
    AppSpec, Cursor, Cx, Drag, El, LiveRegion, Phase, Player, PlayerState, SurfaceFit, Tx, Waker,
    col, el, row, text,
};

use crate::icons::{Icon, icon};
use crate::tokens::{ContrastMode, Tokens, text_on_accent};
use crate::{ThemeMode, UiIntent};

const WINDOW_SIZE: (f32, f32) = (900.0, 620.0);
const GRIP: f32 = 14.0;
const STEP: Duration = Duration::from_nanos(33_333_400);
const PAGE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreviewAction {
    Save,
    Copy,
    Reveal,
    AcceptTrim(Range<Duration>),
    Discard,
    Closed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Timeline {
    duration: Duration,
    start: Duration,
    end: Duration,
    position: Duration,
}

#[derive(Clone, Copy)]
enum Handle {
    Position,
    Start,
    End,
}

impl Handle {
    const fn key(self) -> &'static str {
        match self {
            Self::Position => "video-seek",
            Self::Start => "video-trim-start",
            Self::End => "video-trim-end",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Position => "Playback position",
            Self::Start => "Trim start",
            Self::End => "Trim end",
        }
    }
}

impl Timeline {
    fn full(duration: Duration) -> Self {
        Self {
            duration,
            end: duration,
            ..Self::default()
        }
    }

    fn selection(self) -> Range<Duration> {
        self.start..self.end
    }

    fn has_trim(self) -> bool {
        self.start != Duration::ZERO || self.end != self.duration
    }

    fn get(self, handle: Handle) -> Duration {
        match handle {
            Handle::Position => self.position,
            Handle::Start => self.start,
            Handle::End => self.end,
        }
    }

    fn set(&mut self, handle: Handle, position: Duration) {
        let minimum = STEP.min(self.duration);
        let value = match handle {
            Handle::Position => position.min(self.duration),
            Handle::Start => {
                self.start = position.min(self.end.saturating_sub(minimum));
                self.start
            }
            Handle::End => {
                self.end = position.clamp(self.start + minimum, self.duration);
                self.end
            }
        };
        self.position = value;
    }

    #[allow(clippy::cast_possible_truncation)] // Normalized layout fraction is within 0..=1.
    fn fraction(self, position: Duration) -> f32 {
        if self.duration.is_zero() {
            0.0
        } else {
            position.min(self.duration).div_duration_f64(self.duration) as f32
        }
    }
}

#[derive(Default)]
pub struct PreviewState {
    player: Option<Player>,
    waker: Option<Waker>,
    timeline: Timeline,
    drag_snapshot: Option<Timeline>,
    track_width: f32,
    status: String,
    filename: String,
    window_id: u64,
    sender: Option<Sender<UiIntent>>,
    durable: bool,
    output_busy: bool,
    discard_confirmation: bool,
    theme: ThemeMode,
}

impl fmt::Debug for PreviewState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreviewState")
            .field("window_id", &self.window_id)
            .field("timeline", &self.timeline)
            .finish_non_exhaustive()
    }
}

impl PreviewState {
    pub fn new(
        window_id: u64,
        source: PathBuf,
        durable: bool,
        theme: ThemeMode,
        sender: Sender<UiIntent>,
    ) -> Self {
        let mut state = Self {
            window_id,
            sender: Some(sender),
            theme,
            ..Self::default()
        };
        state.set_source(source, durable, "");
        state
    }

    pub fn set_source(&mut self, path: PathBuf, durable: bool, message: &str) {
        let muted = self.player.as_ref().is_some_and(Player::muted);
        self.player = None;
        self.filename = path.file_name().map_or_else(
            || "Recording".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let player = Player::file(path);
        player.set_muted(muted);
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        player.preload();
        self.player = Some(player);
        self.timeline = Timeline::default();
        self.drag_snapshot = None;
        self.durable = durable;
        self.output_busy = false;
        self.discard_confirmation = false;
        self.status = if message.is_empty() && !durable {
            "Save video to keep this recording".to_owned()
        } else {
            message.to_owned()
        };
    }

    pub fn finish_action(&mut self, message: String) {
        self.status = message;
        self.output_busy = false;
    }

    pub fn set_theme(&mut self, theme: ThemeMode) {
        self.theme = theme;
    }

    fn dispatch(&self, action: PreviewAction) -> bool {
        self.sender.as_ref().is_some_and(|sender| {
            sender
                .send(UiIntent::VideoPreview {
                    window_id: self.window_id,
                    action,
                })
                .is_ok()
        })
    }

    fn busy(&mut self, action: PreviewAction, label: &str) {
        if !self.output_busy && self.dispatch(action) {
            self.pause();
            self.output_busy = true;
            label.clone_into(&mut self.status);
        }
    }

    fn pause(&self) {
        if let Some(player) = &self.player {
            player.pause();
        }
    }

    fn seek(&self) {
        if let Some(player) = &self.player {
            player.seek(self.timeline.position.as_secs_f64());
        }
    }

    fn toggle_play(&mut self) {
        let Some(player) = &self.player else { return };
        if player.is_playing() {
            player.pause();
        } else {
            if matches!(player.state(), PlayerState::Ended)
                || self.timeline.position < self.timeline.start
                || self.timeline.position >= self.timeline.end
            {
                self.timeline.position = self.timeline.start;
                self.seek();
            }
            player.play();
        }
    }

    fn reject_trim(&mut self) {
        self.pause();
        self.timeline = Timeline::full(self.timeline.duration);
        self.seek();
        "Trim rejected".clone_into(&mut self.status);
    }

    fn change(&mut self, handle: Handle, position: Duration) {
        if self.output_busy || self.timeline.duration.is_zero() {
            return;
        }
        self.pause();
        self.timeline.set(handle, position);
        self.seek();
    }

    fn drag(&mut self, handle: Handle, drag: &Drag, on_rail: bool) {
        if self.output_busy || self.timeline.duration.is_zero() {
            return;
        }
        if drag.phase == Phase::Down {
            self.pause();
            self.drag_snapshot = Some(self.timeline);
        }
        if drag.cancelled() {
            if let Some(snapshot) = self.drag_snapshot.take() {
                self.timeline = snapshot;
                self.seek();
            }
            return;
        }
        let span = (self.track_width - 2.0 * GRIP).max(1.0);
        let ratio = if on_rail {
            (drag.x - GRIP) / span
        } else if let Some(initial) = self.drag_snapshot {
            initial.fraction(initial.get(handle)) + drag.dx / span
        } else {
            return;
        };
        if ratio.is_finite() {
            self.timeline.set(
                handle,
                self.timeline
                    .duration
                    .mul_f64(f64::from(ratio.clamp(0.0, 1.0))),
            );
            self.seek();
        }
        if drag.phase == Phase::Up {
            self.drag_snapshot = None;
        }
    }
}

fn setup(state: &mut PreviewState, waker: Waker) {
    if let Some(player) = &state.player {
        player.set_waker(waker.clone());
    }
    state.waker = Some(waker);
}

fn poll(state: &mut PreviewState, _: f64, tx: &mut Tx) -> bool {
    let Some(player) = &state.player else {
        return false;
    };
    let previous = state.timeline;
    if state.timeline.duration.is_zero()
        && let Some(duration) = player
            .duration()
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
    {
        state.timeline = Timeline::full(duration);
    }
    let playing = player.is_playing();
    let position = Duration::try_from_secs_f64(player.time())
        .unwrap_or(state.timeline.position)
        .min(state.timeline.duration);
    let label_interval = Duration::from_millis(80);
    if state.drag_snapshot.is_none()
        && (!playing || position.abs_diff(state.timeline.position) >= label_interval)
    {
        state.timeline.position = position;
    }
    if playing && state.drag_snapshot.is_none() {
        if state.timeline.has_trim() && position >= state.timeline.end {
            player.pause();
            state.timeline.position = state.timeline.end;
            state.seek();
        } else {
            let tick = if state.timeline.has_trim() { 24 } else { 80 };
            tx.wake_after(Duration::from_millis(tick));
        }
    }
    previous != state.timeline
}

fn time_label(time: Duration) -> String {
    let seconds = time.as_secs();
    let hours = seconds / 3600;
    let minutes = seconds / 60 % 60;
    let seconds = seconds % 60;
    let centiseconds = time.subsec_millis() / 10;
    if hours == 0 {
        format!("{minutes:02}:{seconds:02}.{centiseconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}.{centiseconds:02}")
    }
}

fn button(
    tokens: &Tokens,
    key: &'static str,
    label: &'static str,
    glyph: Icon,
    primary: bool,
    enabled: bool,
    action: impl Fn(&mut PreviewState, &mut Tx) + 'static,
) -> El {
    let transport = matches!(
        glyph,
        Icon::PauseRecording | Icon::ResumeRecording | Icon::SystemSound | Icon::SystemSoundMuted
    );
    let (fill, foreground) = if primary && enabled {
        (
            tokens.accent,
            text_on_accent(tokens.dark, tokens.high_contrast, tokens.selection_text),
        )
    } else {
        (
            if transport {
                tokens.bar_bg
            } else {
                tokens.button_face
            },
            if enabled {
                tokens.button_text
            } else {
                tokens.text_disabled
            },
        )
    };
    let mut control = row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .disabled(!enabled)
        .cursor(Cursor::Pointer)
        .center()
        .h(34.0)
        .px(10.0)
        .gap(6.0)
        .radius(7.0)
        .fill(fill)
        .border(if transport { 0.0 } else { 1.0 }, tokens.border_subtle)
        .focus_ring(2.0, 1.0, tokens.focus)
        .hover(if primary && enabled && tokens.high_contrast {
            tokens.accent
        } else if primary && enabled {
            tokens.accent_hover
        } else {
            tokens.surface_2
        });
    if enabled {
        control = control.on_press_tx(action);
    }
    control = control.child(icon(glyph, foreground).size(16.0, 16.0).a11y_hidden());
    if matches!(glyph, Icon::Copy | Icon::Save) || label == "Confirm discard" {
        control = control.child(
            text(label)
                .font(type_::LABEL)
                .color(foreground)
                .a11y_hidden(),
        );
    }
    control
}

fn marker(state: &PreviewState, tokens: &Tokens, handle: Handle, x: f32) -> El {
    let timeline = state.timeline;
    let value = timeline.get(handle);
    let (top, height, width) = match handle {
        Handle::Position => (0.0, 16.0, 18.0),
        _ => (18.0, 22.0, GRIP),
    };
    let grip = match handle {
        Handle::Position => el()
            .size(12.0, 12.0)
            .radius(6.0)
            .border(2.0, tokens.border_strong)
            .fill(tokens.active_mark),
        _ => el()
            .size(12.0, 18.0)
            .radius(4.0)
            .fill(tokens.active_mark)
            .center()
            .child(el().size(2.0, 8.0).radius(1.0).fill(text_on_accent(
                tokens.dark,
                tokens.high_contrast,
                tokens.selection_text,
            ))),
    };
    let (low, high) = match handle {
        Handle::Start => (
            Duration::ZERO,
            timeline.end.saturating_sub(STEP.min(timeline.duration)),
        ),
        Handle::End => (
            timeline.start + STEP.min(timeline.duration),
            timeline.duration,
        ),
        Handle::Position => (Duration::ZERO, timeline.duration),
    };
    el().key(handle.key())
        .role("slider")
        .label(handle.label())
        .help(handle.label())
        .a11y_value(time_label(value))
        .range_value(value.as_secs_f64(), low.as_secs_f64(), high.as_secs_f64())
        .range_step(STEP.as_secs_f64())
        .focusable(true)
        .disabled(timeline.duration.is_zero() || state.output_busy)
        .cursor(Cursor::Pointer)
        .focus_ring(2.0, 1.0, tokens.focus)
        .absolute(x - width / 2.0, top)
        .size(width, height)
        .center()
        .child(grip)
        .on_drag(move |state: &mut PreviewState, drag, _| state.drag(handle, drag, false))
        .touch_drags_at_once()
        .on_step(move |state: &mut PreviewState, step, _| {
            let value = state.timeline.get(handle);
            let increment = if step.abs() > 1 { PAGE } else { STEP };
            state.change(
                handle,
                if step > 0 {
                    value.saturating_add(increment)
                } else {
                    value.saturating_sub(increment)
                },
            );
        })
        .on_step_limit(move |state: &mut PreviewState, max, _| {
            state.change(
                handle,
                if max {
                    state.timeline.duration
                } else {
                    Duration::ZERO
                },
            );
        })
}

fn track(state: &PreviewState, tokens: &Tokens) -> El {
    let timeline = state.timeline;
    let span = (state.track_width - 2.0 * GRIP).max(0.0);
    let x = |value| GRIP + span * timeline.fraction(value);
    let start = x(timeline.start);
    let end = x(timeline.end);
    let position = x(timeline.position);
    // Keep both grips reachable even when the selection is shorter than one grip.
    let spread = (GRIP - (end - start)).max(0.0) / 2.0;
    el().key("video-timeline")
        .grow(1.0)
        .h(42.0)
        .on_layout(|state: &mut PreviewState, rect| state.track_width = rect[2])
        .child(
            el().key("video-rail")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .cursor(Cursor::Pointer)
                .on_drag(|state: &mut PreviewState, drag, _| {
                    state.drag(Handle::Position, drag, true)
                })
                .touch_drags_at_once()
                .child(
                    el().absolute(GRIP, 27.0)
                        .size(span, 4.0)
                        .radius(2.0)
                        .fill(tokens.border_strong),
                )
                .child(
                    el().absolute(start, 27.0)
                        .size(end - start, 4.0)
                        .fill(tokens.active_mark),
                )
                .child(
                    el().absolute(position - 1.0, 9.0)
                        .size(2.0, 20.0)
                        .fill(tokens.active_mark),
                ),
        )
        .child(marker(state, tokens, Handle::Start, start - spread))
        .child(marker(state, tokens, Handle::End, end + spread))
        .child(marker(state, tokens, Handle::Position, position))
}

fn playback_controls(state: &PreviewState, tokens: &Tokens) -> El {
    let playing = state.player.as_ref().is_some_and(Player::is_playing);
    let muted = state.player.as_ref().is_some_and(Player::muted);
    let ready = !state.timeline.duration.is_zero() && !state.output_busy;
    row()
        .w_full()
        .center_y()
        .gap(8.0)
        .px(8.0)
        .h(56.0)
        .radius(9.0)
        .fill(tokens.bar_bg)
        .border(1.0, tokens.border_subtle)
        .child(button(
            tokens,
            "video-play",
            if playing { "Pause" } else { "Play" },
            if playing {
                Icon::PauseRecording
            } else {
                Icon::ResumeRecording
            },
            false,
            ready,
            |state, _| state.toggle_play(),
        ))
        .child(track(state, tokens))
        .child(button(
            tokens,
            "video-mute",
            if muted { "Unmute" } else { "Mute" },
            if muted {
                Icon::SystemSoundMuted
            } else {
                Icon::SystemSound
            },
            false,
            ready,
            |state, _| {
                if let Some(player) = &state.player {
                    player.set_muted(!player.muted());
                }
            },
        ))
}

fn actions(state: &PreviewState, tokens: &Tokens) -> El {
    let changed = state.timeline.has_trim() && !state.output_busy;
    let ready = !state.timeline.has_trim() && !state.output_busy;
    let mut toolbar = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(&state.filename)
                .truncate_middle()
                .font(type_::BODY)
                .color(tokens.text_primary)
                .grow(1.0)
                .shrink(),
        )
        .child(button(
            tokens,
            "video-reject",
            "Reject trim",
            Icon::Cancel,
            false,
            changed,
            |state, _| state.reject_trim(),
        ))
        .child(button(
            tokens,
            "video-accept",
            "Accept trim",
            Icon::Confirm,
            changed,
            changed,
            |state, _| {
                state.busy(
                    PreviewAction::AcceptTrim(state.timeline.selection()),
                    "Rendering trimmed video…",
                )
            },
        ))
        .child(el().size(1.0, 20.0).fill(tokens.border_subtle));
    if !state.durable {
        let label = if state.discard_confirmation {
            "Confirm discard"
        } else {
            "Discard"
        };
        toolbar = toolbar.child(button(
            tokens,
            "video-discard",
            label,
            Icon::Delete,
            false,
            !state.output_busy,
            |state, _| {
                if state.discard_confirmation {
                    state.player = None;
                    state.busy(PreviewAction::Discard, "Discarding recording…");
                } else {
                    state.discard_confirmation = true;
                    state.pause();
                    "Confirm discard to remove this unsaved recording"
                        .clone_into(&mut state.status);
                }
            },
        ));
    }
    toolbar
        .child(button(
            tokens,
            "video-reveal",
            "Open in folder",
            Icon::Folder,
            false,
            !state.output_busy,
            |state, _| state.busy(PreviewAction::Reveal, "Opening File Explorer…"),
        ))
        .child(button(
            tokens,
            "video-copy",
            "Copy",
            Icon::Copy,
            false,
            ready,
            |state, _| state.busy(PreviewAction::Copy, "Copying video…"),
        ))
        .child(button(
            tokens,
            "video-save",
            "Save",
            Icon::Save,
            !state.durable,
            ready,
            |state, _| state.busy(PreviewAction::Save, "Saving video…"),
        ))
}

fn view(state: &PreviewState, cx: &mut Cx<PreviewState>) -> El {
    let tokens = Tokens::resolve_system(
        state.theme.resolve(cx.system_dark()),
        ContrastMode::Normal,
        cx.system_contrast(),
    );
    cx.foreground(tokens.text_primary);
    cx.caption_color(tokens.app_bg);
    let mut canvas = el()
        .key("video-preview-canvas")
        .w_full()
        .grow(1.0)
        .radius(10.0)
        .border(1.0, tokens.border_subtle)
        .fill(tokens.canvas_gutter);
    let status = match state.player.as_ref().map(Player::state) {
        Some(PlayerState::Failed(error)) => format!("Playback failed. {error}"),
        Some(PlayerState::Loading) if state.status.is_empty() => "Opening recordingâ€¦".to_owned(),
        _ => state.status.clone(),
    };
    if let Some(player) = &state.player {
        canvas = canvas.video(player, SurfaceFit::Fit);
    }
    col()
        .key("recording-preview")
        .w_full()
        .h_full()
        .padding(16.0)
        .gap(10.0)
        .fill(tokens.app_bg)
        .child(actions(state, &tokens))
        .child(canvas)
        .child(playback_controls(state, &tokens))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(
                    text(&status)
                        .truncate_middle()
                        .help(status)
                        .key("video-status")
                        .role("status")
                        .live_region(LiveRegion::Polite)
                        .font(type_::LABEL)
                        .color(tokens.text_secondary)
                        .grow(1.0)
                        .shrink(),
                )
                .child(
                    text(if state.timeline.has_trim() {
                        format!(
                            "Trim  {} to {}",
                            time_label(state.timeline.start),
                            time_label(state.timeline.end)
                        )
                    } else {
                        String::new()
                    })
                    .font(type_::LABEL)
                    .color(tokens.text_secondary),
                )
                .child(
                    text(format!(
                        "{} / {}",
                        time_label(state.timeline.position),
                        time_label(state.timeline.duration)
                    ))
                    .font(type_::LABEL)
                    .color(tokens.text_secondary),
                ),
        )
}

pub fn preview_spec() -> AppSpec<PreviewState> {
    AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        min_size: Some((510.0, 340.0)),
        ..AppSpec::new(
            "ReClip recording preview",
            WINDOW_SIZE,
            PreviewState::default,
            view,
        )
    }
}

pub fn preview_closed(state: &mut PreviewState, _: &mut Tx) {
    state.player = None;
    state.dispatch(PreviewAction::Closed);
}

pub fn preview_visibility(state: &mut PreviewState, visible: bool, _: &mut Tx) {
    if !visible {
        state.pause();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use rune::{Env, Key, KeyEvent, Runtime};

    use super::*;

    fn runtime(durable: bool) -> (Runtime<PreviewState>, Receiver<UiIntent>) {
        let (sender, receiver) = mpsc::channel();
        let state = PreviewState {
            sender: Some(sender),
            filename: "Fixture.mp4".to_owned(),
            window_id: 7,
            durable,
            timeline: Timeline::full(Duration::from_secs(10)),
            ..PreviewState::default()
        };
        let mut runtime = Runtime::new(state, view, WINDOW_SIZE, Env::new(true, 1.0));
        runtime.frame(0.0);
        (runtime, receiver)
    }

    fn click(runtime: &mut Runtime<PreviewState>, key: &str) {
        let (x, y) = runtime.find(key).unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
    }

    #[test]
    fn native_trim_bounds_keep_short_and_long_ranges_nonempty() {
        let length = Duration::from_hours(12);
        let mut timeline = Timeline::full(length);
        timeline.set(Handle::Start, length);
        timeline.set(Handle::End, Duration::ZERO);
        assert_eq!(timeline.end.checked_sub(timeline.start), Some(STEP));
        assert!((timeline.fraction(timeline.start) - 1.0).abs() < 0.0001);
        assert_eq!(time_label(length), "12:00:00.00");
        let tiny_length = Duration::from_millis(10);
        let mut tiny = Timeline::full(tiny_length);
        tiny.set(Handle::Start, tiny_length);
        tiny.set(Handle::End, Duration::ZERO);
        assert_eq!(tiny.selection(), Duration::ZERO..tiny_length);
    }

    #[test]
    fn trim_sliders_accept_exact_range_and_reject_resets_without_output() {
        let (mut runtime, receiver) = runtime(true);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Playback position"));
        assert!(tree.contains("Trim start"));
        assert!(tree.contains("Trim end"));
        assert!(runtime.find("video-save").is_some());

        click(&mut runtime, "video-accept");
        assert!(receiver.try_recv().is_err());

        click(&mut runtime, "video-trim-start");
        runtime.key(KeyEvent::from(Key::Right));
        runtime.frame(0.0);
        assert!(runtime.state.timeline.start > Duration::ZERO);
        click(&mut runtime, "video-reject");
        assert_eq!(
            runtime.state.timeline,
            Timeline::full(Duration::from_secs(10))
        );
        assert!(receiver.try_recv().is_err());

        click(&mut runtime, "video-trim-start");
        runtime.key(KeyEvent::from(Key::Right));
        runtime.frame(0.0);
        let selection = runtime.state.timeline.selection();
        assert!(selection.start > Duration::ZERO);
        click(&mut runtime, "video-accept");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::VideoPreview {
                window_id: 7,
                action: PreviewAction::AcceptTrim(selection.clone()),
            }
        );
        assert!(runtime.state.output_busy);
        runtime.update(|state, _| state.finish_action("Output failed".to_owned()));
        runtime.frame(0.0);
        assert_eq!(runtime.state.timeline.selection(), selection);
        assert!(!runtime.state.output_busy);
    }

    #[test]
    fn pending_recording_can_save_or_confirm_discard() {
        let (mut runtime, receiver) = runtime(false);
        click(&mut runtime, "video-save");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::VideoPreview {
                window_id: 7,
                action: PreviewAction::Save,
            }
        );
        runtime.update(|state, _| state.finish_action("Output failed".to_owned()));
        runtime.frame(0.0);
        click(&mut runtime, "video-discard");
        assert!(receiver.try_recv().is_err());
        click(&mut runtime, "video-discard");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::VideoPreview {
                window_id: 7,
                action: PreviewAction::Discard,
            }
        );
    }

    #[test]
    fn rail_seeks_without_trimming_and_file_actions_target_the_preview() {
        let (mut runtime, receiver) = runtime(false);
        click(&mut runtime, "video-rail");
        assert!(
            runtime
                .state
                .timeline
                .position
                .abs_diff(Duration::from_secs(5))
                < Duration::from_millis(80)
        );
        assert!(!runtime.state.timeline.has_trim());
        for (key, action) in [
            ("video-copy", PreviewAction::Copy),
            ("video-reveal", PreviewAction::Reveal),
        ] {
            click(&mut runtime, key);
            assert_eq!(
                receiver.try_recv().unwrap(),
                UiIntent::VideoPreview {
                    window_id: 7,
                    action
                }
            );
            runtime.update(|state, _| state.finish_action(String::new()));
            runtime.frame(0.0);
        }
    }

    #[test]
    fn full_range_end_thumb_can_be_dragged_from_its_center() {
        let (mut runtime, _) = runtime(false);
        let (x, y) = runtime.find("video-trim-end").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_move(x - 80.0, y);
        runtime.pointer_up(x - 80.0, y);
        runtime.frame(0.0);
        assert!(runtime.state.timeline.end < Duration::from_secs(9));
        assert_eq!(runtime.state.timeline.start, Duration::ZERO);
    }
}
