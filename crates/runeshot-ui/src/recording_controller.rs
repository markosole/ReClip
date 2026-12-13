//! Presentation for a broker-owned recording session.

use std::{sync::mpsc::Sender, time::Duration};

use rune::{
    ConfiguredOverlay, Cursor, Cx, Display, El, Key, KeyEvent, KeyPolicy, LiveRegion, OverlayInput,
    OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, Tx, col, el, row, text,
    tok::type_,
};
use runeshot_domain::{DocumentRect, RecordingSessionId};

use crate::{
    UiIntent,
    icons::{Icon, icon},
    tokens::{ContrastMode, Tokens},
};

const SIZE: (f32, f32) = (376.0, 48.0);
const MARGIN: f64 = 16.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordingIntent {
    Pause,
    Resume,
    Stop,
    Cancel,
    MuteMicrophone(bool),
    MuteSystemSound(bool),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AudioControl {
    #[default]
    Pending,
    Unavailable,
    Muted,
    Enabled,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AudioControls {
    pub microphone: AudioControl,
    pub system_sound: AudioControl,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControllerStatus {
    Starting,
    Countdown { remaining_secs: u8 },
    Recording { elapsed: Duration },
    Paused { elapsed: Duration },
    Finalizing,
}

impl ControllerStatus {
    fn display_precision(self) -> Self {
        match self {
            Self::Recording { elapsed } => Self::Recording {
                elapsed: Duration::from_secs(elapsed.as_secs()),
            },
            Self::Paused { elapsed } => Self::Paused {
                elapsed: Duration::from_secs(elapsed.as_secs()),
            },
            _ => self,
        }
    }

    const fn accepts(self, intent: RecordingIntent) -> bool {
        match self {
            Self::Starting | Self::Countdown { .. } => matches!(
                intent,
                RecordingIntent::Cancel
                    | RecordingIntent::MuteMicrophone(_)
                    | RecordingIntent::MuteSystemSound(_)
            ),
            Self::Recording { .. } => !matches!(intent, RecordingIntent::Resume),
            Self::Paused { .. } => !matches!(intent, RecordingIntent::Pause),
            Self::Finalizing => false,
        }
    }

    const fn phase(self) -> &'static str {
        match self {
            Self::Starting => "Starting recording",
            Self::Countdown { .. } => "Recording countdown",
            Self::Recording { .. } => "Recording",
            Self::Paused { .. } => "Recording paused",
            Self::Finalizing => "Saving recording",
        }
    }

    fn detail(self) -> String {
        match self {
            Self::Countdown { remaining_secs } => format!("Starts in {remaining_secs} s"),
            Self::Recording { elapsed } | Self::Paused { elapsed } => elapsed_label(elapsed),
            Self::Starting | Self::Finalizing => String::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct ControllerState {
    active: Option<(RecordingSessionId, ControllerStatus)>,
    sender: Option<Sender<UiIntent>>,
    audio: AudioControls,
    confirm_discard: bool,
}

impl ControllerState {
    #[must_use]
    pub fn with_intent_sender(mut self, sender: Sender<UiIntent>) -> Self {
        self.sender = Some(sender);
        self
    }

    /// Updates the displayed session. Returns false for unchanged, sub-second telemetry.
    pub fn set_status(&mut self, session_id: RecordingSessionId, status: ControllerStatus) -> bool {
        let next = Some((session_id, status.display_precision()));
        let changed = self.active != next;
        let new_session = self
            .active
            .is_none_or(|(previous, _)| previous != session_id);
        if new_session {
            self.audio = AudioControls::default();
        }
        if new_session || matches!(status, ControllerStatus::Finalizing) {
            self.confirm_discard = false;
        }
        self.active = next;
        changed
    }

    pub fn set_audio(&mut self, audio: AudioControls) -> bool {
        let changed = self.audio != audio;
        self.audio = audio;
        changed
    }

    pub fn clear(&mut self) {
        self.active = None;
        self.audio = AudioControls::default();
        self.confirm_discard = false;
    }

    fn dispatch(&self, intent: RecordingIntent) {
        if let (Some((session_id, status)), Some(sender)) = (self.active, &self.sender)
            && status.accepts(intent)
        {
            let _disconnected = sender.send(UiIntent::Recording { session_id, intent });
        }
    }

    fn show_discard_confirmation(&mut self, tx: &mut Tx) {
        self.confirm_discard = true;
        tx.focus("keep-recording", true);
    }

    fn dismiss_discard_confirmation(&mut self, tx: &mut Tx) {
        self.confirm_discard = false;
        tx.focus("discard-recording", true);
    }
}

fn elapsed_label(elapsed: Duration) -> String {
    let total = elapsed.as_secs();
    let hours = total / 3_600;
    let minutes = total / 60 % 60;
    let seconds = total % 60;
    if hours == 0 {
        format!("{minutes:02}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

fn controller_key(state: &mut ControllerState, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape && state.confirm_discard {
        state.dismiss_discard_confirmation(tx);
        true
    } else {
        false
    }
}

fn action_button(
    tokens: &Tokens,
    key: &'static str,
    label: &'static str,
    visible: Option<&'static str>,
    glyph: Icon,
    run: impl Fn(&mut ControllerState, &mut Tx) + 'static,
) -> El {
    let mut button = row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(34.0)
        .gap(4.0)
        .center()
        .radius(7.0)
        .fill(tokens.button_face)
        .border(1.0, tokens.border_subtle)
        .hover(if tokens.high_contrast {
            tokens.button_face
        } else {
            tokens.surface_2
        })
        .press(if tokens.high_contrast {
            tokens.button_face
        } else {
            tokens.surface_3
        })
        .focus_ring(2.0, 1.0, tokens.focus)
        .child(icon(glyph, tokens.button_text).size(18.0, 18.0));
    if let Some(visible) = visible {
        button = button.px(7.0).child(
            text(visible)
                .font(type_::LABEL)
                .color(tokens.button_text)
                .a11y_hidden(),
        );
    } else {
        button = button.w(34.0);
    }
    button.on_press_tx(run)
}

fn audio_button(tokens: &Tokens, control: AudioControl, microphone: bool) -> El {
    let enabled = control == AudioControl::Enabled;
    let available = enabled || control == AudioControl::Muted;
    let (key, label, glyph, intent) = match (microphone, control) {
        (true, AudioControl::Enabled) => (
            "recording-microphone",
            "Mute microphone",
            Icon::Microphone,
            RecordingIntent::MuteMicrophone(true),
        ),
        (true, _) => (
            "recording-microphone",
            match control {
                AudioControl::Muted => "Unmute microphone",
                AudioControl::Pending => "Detecting microphone",
                _ => "Microphone unavailable",
            },
            Icon::MicrophoneMuted,
            RecordingIntent::MuteMicrophone(false),
        ),
        (false, AudioControl::Enabled) => (
            "recording-system-sound",
            "Mute system sound",
            Icon::SystemSound,
            RecordingIntent::MuteSystemSound(true),
        ),
        (false, _) => (
            "recording-system-sound",
            match control {
                AudioControl::Muted => "Unmute system sound",
                AudioControl::Pending => "Detecting system sound",
                _ => "System sound unavailable",
            },
            Icon::SystemSoundMuted,
            RecordingIntent::MuteSystemSound(false),
        ),
    };
    action_button(tokens, key, label, None, glyph, move |state, _| {
        if available {
            state.dispatch(intent);
        }
    })
    .disabled(!available)
    .opacity(if available { 1.0 } else { 0.48 })
}

fn discard_confirmation(pill: El, tokens: &Tokens) -> El {
    pill.child(text("Discard recording?").font(type_::LABEL).grow(1.0))
        .child(action_button(
            tokens,
            "keep-recording",
            "Keep recording",
            Some("Keep"),
            Icon::Confirm,
            ControllerState::dismiss_discard_confirmation,
        ))
        .child(action_button(
            tokens,
            "confirm-discard",
            "Discard recording",
            Some("Discard"),
            Icon::Cancel,
            |state, _| state.dispatch(RecordingIntent::Cancel),
        ))
}

fn view(state: &ControllerState, cx: &mut Cx<ControllerState>) -> El {
    let Some((_, status)) = state.active else {
        return el();
    };
    let tokens = Tokens::resolve_system(true, ContrastMode::Normal, cx.system_contrast());
    cx.foreground(tokens.text_primary);
    let mut pill = row()
        .key("recording-controller")
        .instant_changes()
        .role("toolbar")
        .label("Recording controls")
        .w_full()
        .h_full()
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(10.0)
        .fill(tokens.bar_bg.alpha(0.97))
        .border(1.0, tokens.border_strong);
    if state.confirm_discard {
        return discard_confirmation(pill, &tokens);
    }
    let indicator = if matches!(status, ControllerStatus::Recording { .. }) {
        tokens.danger
    } else {
        tokens.text_secondary
    };
    let detail = status.detail();
    pill = pill.child(
        row()
            .key("recording-drag-handle")
            .grow(1.0)
            .h_full()
            .gap(7.0)
            .center_y()
            .cursor(Cursor::Grab)
            .window_drag()
            .child(
                el().size(8.0, 8.0)
                    .radius(4.0)
                    .fill(indicator)
                    .a11y_hidden(),
            )
            .child(
                col()
                    .child(
                        text(status.phase())
                            .key("recording-phase")
                            .role("status")
                            .live_region(LiveRegion::Polite)
                            .font(type_::LABEL),
                    )
                    .children((!detail.is_empty()).then(|| {
                        text(detail)
                            .key("recording-detail")
                            .font(type_::LABEL)
                            .color(tokens.text_secondary)
                    })),
            ),
    );
    if !matches!(status, ControllerStatus::Finalizing) {
        pill = pill
            .child(audio_button(&tokens, state.audio.microphone, true))
            .child(audio_button(&tokens, state.audio.system_sound, false));
    }
    controller_actions(pill, status, &tokens)
}

fn controller_actions(pill: El, status: ControllerStatus, tokens: &Tokens) -> El {
    match status {
        ControllerStatus::Recording { .. } | ControllerStatus::Paused { .. } => {
            let (intent, visible, glyph) = if matches!(status, ControllerStatus::Paused { .. }) {
                (RecordingIntent::Resume, "Resume", Icon::ResumeRecording)
            } else {
                (RecordingIntent::Pause, "Pause", Icon::PauseRecording)
            };
            pill.child(action_button(
                tokens,
                "toggle-recording-pause",
                glyph.name(),
                Some(visible),
                glyph,
                move |state, _| state.dispatch(intent),
            ))
            .child(action_button(
                tokens,
                "stop-recording",
                "Stop and save recording",
                Some("Stop"),
                Icon::StopRecording,
                |state, _| state.dispatch(RecordingIntent::Stop),
            ))
            .child(action_button(
                tokens,
                "discard-recording",
                "Discard recording",
                None,
                Icon::Cancel,
                ControllerState::show_discard_confirmation,
            ))
        }
        ControllerStatus::Starting | ControllerStatus::Countdown { .. } => {
            pill.child(action_button(
                tokens,
                "cancel-recording",
                "Cancel recording",
                Some("Cancel"),
                Icon::Cancel,
                |state, _| state.dispatch(RecordingIntent::Cancel),
            ))
        }
        ControllerStatus::Finalizing => pill,
    }
}

/// Creates an input-enabled utility overlay which requests native capture exclusion. The host
/// positions and shows it only for a live session.
pub fn configured_controller() -> ConfiguredOverlay<ControllerState> {
    let mut spec = OverlaySpec::new("ReClip recording controls", SIZE, view);
    spec.interactive = true;
    spec.options(OverlayOptions {
        level: OverlayLevel::AboveOverlays,
        exclude_from_capture: true,
        keys: KeyPolicy::OnDemand,
        input: OverlayInput::All,
        ..OverlayOptions::default()
    })
    .on_key(controller_key)
    .release_gpu_when_hidden()
}

/// Anchors the capture-excluded controller at the top center of the target display's work area.
#[allow(clippy::cast_possible_truncation)] // Rune accepts f32 local layout coordinates.
pub fn controller_placement(
    display: &Display,
    work_area: Option<DocumentRect>,
) -> OverlayPlacement {
    let [left, top, width, height] = display.native_bounds();
    let scale = if display.scale.is_finite() && display.scale > 0.0 {
        display.scale
    } else {
        1.0
    };
    let display_bounds =
        DocumentRect::from_edges(left, top, left + width.max(1.0), top + height.max(1.0))
            .expect("a Rune display provides finite native coordinates");
    let area = work_area
        .and_then(|work| work.intersection(display_bounds))
        .unwrap_or(display_bounds);
    let margin = MARGIN * scale;
    let area_width = area.size().width();
    let area_height = area.size().height();
    let vertical_inset = margin.min((area_height - f64::from(SIZE.1) * scale).max(0.0) * 0.5);
    let width = (f64::from(SIZE.0) * scale).min(area_width);
    let height = (f64::from(SIZE.1) * scale).min(area_height);
    let x = area.left() + (area_width - width) * 0.5;
    let y = area.top() + vertical_inset;
    OverlayPlacement::Rect {
        x: ((x - left) / scale) as f32,
        y: ((y - top) / scale) as f32,
        width: (width / scale) as f32,
        height: (height / scale) as f32,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use rune::{Env, Runtime};

    use super::*;

    fn runtime(
        status: ControllerStatus,
    ) -> (
        RecordingSessionId,
        Runtime<ControllerState>,
        Receiver<UiIntent>,
    ) {
        let id = RecordingSessionId::new();
        let (send, receive) = channel();
        let mut state = ControllerState::default().with_intent_sender(send);
        state.set_status(id, status);
        let mut runtime = Runtime::new(state, view, SIZE, Env::new(true, 1.0));
        runtime.on_key = Some(controller_key);
        runtime.frame(0.0);
        (id, runtime, receive)
    }

    fn press(runtime: &mut Runtime<ControllerState>, key: &str) {
        let (x, y) = runtime.find(key).expect("visible controller action");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
    }

    #[test]
    fn live_controller_routes_actions_to_its_session() {
        let elapsed = Duration::from_secs(61);
        let (session_id, mut runtime, receiver) = runtime(ControllerStatus::Recording { elapsed });
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("01:01"));
        assert!(tree.contains("Pause recording"));

        let (x, y) = runtime
            .find("recording-phase")
            .expect("visible recording status");
        runtime.pointer_move(x, y);
        assert_eq!(runtime.cursor(), Cursor::Grab);
        runtime.pointer_down(x, y);
        assert_eq!(
            runtime.take_titlebar_action(),
            Some(rune::TitlebarAction::Drag)
        );
        runtime.pointer_up(x, y);
        assert!(receiver.try_recv().is_err());

        press(&mut runtime, "toggle-recording-pause");
        assert_eq!(runtime.take_titlebar_action(), None);
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Recording {
                session_id,
                intent: RecordingIntent::Pause
            }
        );

        runtime.update(|state, _| {
            state.set_status(session_id, ControllerStatus::Paused { elapsed });
        });
        runtime.frame(0.0);
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("Resume recording")
        );
        press(&mut runtime, "toggle-recording-pause");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Recording {
                session_id,
                intent: RecordingIntent::Resume
            }
        );

        press(&mut runtime, "stop-recording");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Recording {
                session_id,
                intent: RecordingIntent::Stop
            }
        );

        runtime.update(|state, _| {
            state.set_status(session_id, ControllerStatus::Finalizing);
        });
        runtime.frame(0.0);
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("Saving recording")
        );
        assert!(runtime.find("stop-recording").is_none());
    }

    #[test]
    fn discard_requires_confirmation_after_recording_has_started() {
        let (session_id, mut runtime, receiver) = runtime(ControllerStatus::Recording {
            elapsed: Duration::ZERO,
        });
        press(&mut runtime, "discard-recording");
        assert!(runtime.find("confirm-discard").is_some());
        assert!(receiver.try_recv().is_err());

        runtime.key(KeyEvent::from(Key::Escape));
        runtime.frame(0.0);
        assert!(runtime.find("confirm-discard").is_none());
        assert!(receiver.try_recv().is_err());

        press(&mut runtime, "discard-recording");
        press(&mut runtime, "confirm-discard");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Recording {
                session_id,
                intent: RecordingIntent::Cancel
            }
        );
        runtime.update(|state, _| state.clear());
        runtime.frame(0.0);
        assert!(runtime.find("recording-controller").is_none());
    }

    #[test]
    fn countdown_is_cancellable_without_showing_pause_or_stop() {
        let (session_id, mut runtime, receiver) =
            runtime(ControllerStatus::Countdown { remaining_secs: 3 });
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("Starts in 3 s")
        );
        assert!(runtime.find("toggle-recording-pause").is_none());
        assert!(runtime.find("stop-recording").is_none());
        press(&mut runtime, "cancel-recording");
        assert_eq!(
            receiver.try_recv().unwrap(),
            UiIntent::Recording {
                session_id,
                intent: RecordingIntent::Cancel
            }
        );
    }

    #[test]
    fn audio_controls_dispatch_independently_and_disable_missing_devices() {
        let (session_id, mut runtime, receiver) = runtime(ControllerStatus::Recording {
            elapsed: Duration::ZERO,
        });
        runtime.update(|state, _| {
            state.set_audio(AudioControls {
                microphone: AudioControl::Muted,
                system_sound: AudioControl::Enabled,
            });
        });
        runtime.frame(0.0);
        for (key, label, intent) in [
            (
                "recording-microphone",
                "Unmute microphone",
                RecordingIntent::MuteMicrophone(false),
            ),
            (
                "recording-system-sound",
                "Mute system sound",
                RecordingIntent::MuteSystemSound(true),
            ),
        ] {
            assert!(runtime.accessibility_json().to_string().contains(label));
            press(&mut runtime, key);
            assert_eq!(
                receiver.try_recv().unwrap(),
                UiIntent::Recording { session_id, intent }
            );
        }
        runtime.update(|state, _| {
            state.set_audio(AudioControls {
                microphone: AudioControl::Unavailable,
                system_sound: AudioControl::Muted,
            });
        });
        runtime.frame(0.0);
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("Microphone unavailable")
        );
        press(&mut runtime, "recording-microphone");
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn host_updates_render_only_the_visible_elapsed_precision() {
        let id = RecordingSessionId::new();
        let mut state = ControllerState::default();
        let running = |ms| ControllerStatus::Recording {
            elapsed: Duration::from_millis(ms),
        };
        assert!(state.set_status(id, running(1_001)));
        assert!(!state.set_status(id, running(1_999)));
        assert!(state.set_status(id, running(2_000)));
        assert_eq!(elapsed_label(Duration::from_secs(3_661)), "1:01:01");
    }

    #[test]
    fn native_controller_requests_capture_exclusion_and_focus_on_demand() {
        let configured = configured_controller();
        assert!(configured.options.exclude_from_capture);
        assert!(configured.spec.interactive);
        assert_eq!(configured.options.keys, KeyPolicy::OnDemand);
        assert_eq!(configured.spec.size, SIZE);
    }

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> DocumentRect {
        DocumentRect::from_edges(left, top, right, bottom).unwrap()
    }

    fn placement_in_pixels(display: &Display, placement: OverlayPlacement) -> DocumentRect {
        let OverlayPlacement::Rect {
            x,
            y,
            width,
            height,
        } = placement
        else {
            panic!("expected a display-local rect")
        };
        let [left, top, ..] = display.native_bounds();
        let x = left + f64::from(x) * display.scale;
        let y = top + f64::from(y) * display.scale;
        rect(
            x,
            y,
            x + f64::from(width) * display.scale,
            y + f64::from(height) * display.scale,
        )
    }

    #[test]
    fn placement_centers_at_the_top_of_the_work_area_on_mixed_dpi() {
        let work = rect(-1920.0, -360.0, 0.0, 640.0);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let display = Display {
                id: None,
                name: None,
                position: (-1920, -400),
                size: (1920, 1080),
                scale,
                primary: false,
            };
            let placed = placement_in_pixels(&display, controller_placement(&display, Some(work)));
            assert_eq!(placed.intersection(work), Some(placed));
            assert!((placed.top() - (work.top() + MARGIN * scale)).abs() < 0.01);
            assert!((placed.left() + placed.right() - work.left() - work.right()).abs() < 0.01);
        }
    }
}
