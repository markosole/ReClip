//! Multi-display Rune presentation for capture selection.
//!
//! This module deliberately owns no capture session or native window identity. The desktop
//! runtime supplies frozen pixels and metadata and receives typed intents while Rune owns one
//! borderless presentation window per display. Every window points at the same selection.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc::Sender};

use crate::icons::{Icon as ShellIcon, icon as shell_icon};
use crate::tokens::Tokens;
use crate::{CaptureMode, UiIntent};
use rune::tok::type_;
use rune::{
    AppSpec, Color, ConfiguredOverlay, Cursor, Cx, DisplayTarget, Drag, El, Key, KeyEvent,
    KeyPolicy, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, Phase,
    Pixels, SurfaceFit, Tx, Waker, WindowSpec, col, el, row, text,
};
use runeshot_domain::{
    Direction, DocumentPx, DocumentRect, Point, ResizeConstraints, Selection, SelectionHandle,
    Size, Vector,
};

const ACCENT: Color = Color {
    r: 0.239,
    g: 0.588,
    b: 1.0,
    a: 1.0,
};
const PANEL: Color = Color {
    r: 0.055,
    g: 0.063,
    b: 0.078,
    a: 0.94,
};
const TEXT: Color = Color {
    r: 0.96,
    g: 0.97,
    b: 0.99,
    a: 1.0,
};
const MUTED: Color = Color {
    r: 0.68,
    g: 0.72,
    b: 0.79,
    a: 1.0,
};
const VIDEO_SOON_WIDTH: f32 = 96.0;
const COMMAND_BAR_WIDTH: f32 = 482.0 + VIDEO_SOON_WIDTH - COMMAND_CONTROL_WIDTH;
const COMMAND_BAR_HEIGHT: f32 = 46.0;
const COMMAND_BAR_GAP: f32 = 2.0;
const COMMAND_CONTROL_WIDTH: f32 = 34.0;
const COMMAND_CONTROL_HEIGHT: f32 = 32.0;
const COMMAND_CONTROL_MARGIN_X: f32 = 2.0;
const COUNTDOWN_CONTROL_WIDTH: f32 =
    VIDEO_SOON_WIDTH - COMMAND_CONTROL_WIDTH - COMMAND_BAR_GAP - 2.0 * COMMAND_CONTROL_MARGIN_X;
const HANDLE_SIZE: f32 = 12.0;
const REGION_DIM_ALPHA: f32 = 0.45;
const RECORDING_RED: [u8; 4] = [239, 69, 69, 255];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OverlayMode {
    #[default]
    Region,
    Window,
    Display,
    FullDesktop,
}

impl OverlayMode {
    const fn label(self) -> &'static str {
        match self {
            Self::Region => "Region",
            Self::Window => "Window",
            Self::Display => "Display",
            Self::FullDesktop => "Full desktop",
        }
    }

    const fn shortcut(self) -> &'static str {
        match self {
            Self::Region => "1",
            Self::Window => "2",
            Self::Display => "3",
            Self::FullDesktop => "4",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlayOutcome {
    Selecting,
    Confirmed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayIntent {
    SetMedia(CaptureMode),
    SetRecordingCountdown(u8),
    SetMode(OverlayMode),
    Confirm {
        rect: DocumentRect,
        window_id: Option<u64>,
    },
    Cancel,
    ShowHelp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrozenImageMetadata {
    pub frame_id: u64,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub source_label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrozenWindowMetadata {
    pub window_id: u64,
    pub label: String,
    pub rect: DocumentRect,
}

impl FrozenWindowMetadata {
    pub fn new(window_id: u64, label: impl Into<String>, rect: DocumentRect) -> Self {
        Self {
            window_id,
            label: label.into(),
            rect,
        }
    }
}

impl FrozenImageMetadata {
    pub fn new(
        frame_id: u64,
        pixel_width: u32,
        pixel_height: u32,
        source_label: impl Into<String>,
    ) -> Self {
        Self {
            frame_id,
            pixel_width,
            pixel_height,
            source_label: source_label.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OverlayDisplay {
    pub index: usize,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub primary: bool,
}

impl OverlayDisplay {
    pub fn from_rune(index: usize, display: &rune::Display) -> Self {
        let [x, y, width, height] = display.native_bounds();
        Self {
            index,
            label: display
                .name
                .clone()
                .unwrap_or_else(|| format!("Display {}", index + 1)),
            x,
            y,
            width,
            height,
            scale: display.scale.max(0.1),
            primary: display.primary,
        }
    }

    pub fn headless(index: usize, x: f64) -> Self {
        Self {
            index,
            label: format!("Display {}", index + 1),
            x,
            y: 0.0,
            width: 800.0,
            height: 600.0,
            scale: 1.0,
            primary: index == 0,
        }
    }

    pub fn bounds(&self) -> DocumentRect {
        DocumentRect::from_xywh(self.x, self.y, self.width, self.height)
            .expect("Rune displays have non-empty finite bounds")
    }

    fn logical_width(&self) -> f32 {
        ui_scalar(self.width / self.scale)
    }

    fn logical_height(&self) -> f32 {
        ui_scalar(self.height / self.scale)
    }
}

pub struct SharedSelectionPresentation {
    pub selection: Selection<DocumentPx>,
    pub outcome: OverlayOutcome,
    pub active_handle: Option<SelectionHandle>,
    pub help_visible: bool,
    pub selected_window: Option<u64>,
    pub selection_visible: bool,
    pub active_display: usize,
    pub revision: u64,
    wakers: BTreeMap<usize, Waker>,
}

impl std::fmt::Debug for SharedSelectionPresentation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedSelectionPresentation")
            .field("selection", &self.selection)
            .field("outcome", &self.outcome)
            .field("active_handle", &self.active_handle)
            .field("help_visible", &self.help_visible)
            .field("selected_window", &self.selected_window)
            .field("selection_visible", &self.selection_visible)
            .field("active_display", &self.active_display)
            .field("revision", &self.revision)
            .field("waker_count", &self.wakers.len())
            .finish()
    }
}

impl SharedSelectionPresentation {
    pub fn new(bounds: DocumentRect, initial: DocumentRect) -> Self {
        Self {
            selection: Selection::new(
                initial,
                bounds,
                Size::new(48.0, 32.0).expect("fixed minimum size is valid"),
            )
            .expect("initial overlay selection must be within virtual desktop bounds"),
            outcome: OverlayOutcome::Selecting,
            active_handle: None,
            help_visible: false,
            selected_window: None,
            selection_visible: false,
            active_display: 0,
            revision: 0,
            wakers: BTreeMap::new(),
        }
    }

    pub fn for_displays(displays: &[OverlayDisplay]) -> Self {
        let bounds = virtual_bounds(displays);
        let primary = displays
            .iter()
            .find(|display| display.primary)
            .or_else(|| displays.first())
            .cloned()
            .unwrap_or_else(|| OverlayDisplay::headless(0, 0.0));
        let initial = DocumentRect::from_xywh(
            primary.x + primary.width * 0.2,
            primary.y + primary.height * 0.2,
            primary.width * 0.6,
            primary.height * 0.55,
        )
        .expect("default overlay region is non-empty");
        let mut state = Self::new(bounds, initial);
        state.active_display = primary.index;
        state
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.outcome = OverlayOutcome::Selecting;
        for wake in self.wakers.values() {
            wake();
        }
    }

    fn update_region(&mut self, next: Selection<DocumentPx>) {
        if self.selection.rect() == next.rect() {
            return;
        }
        self.selection = Selection::new(next.rect(), self.selection.bounds(), next.minimum_size())
            .expect("the adjusted region remains within its virtual desktop");
        self.changed();
    }

    fn notify(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        for wake in self.wakers.values() {
            wake();
        }
    }
}

#[derive(Debug)]
pub struct OverlayState {
    pub display: OverlayDisplay,
    pub frozen_image: Option<FrozenImageMetadata>,
    pub frozen_pixels: Option<Pixels>,
    pub frozen_windows: Vec<FrozenWindowMetadata>,
    pub hovered_window: Option<u64>,
    pub media: CaptureMode,
    pub mode: OverlayMode,
    pub shared: Arc<Mutex<SharedSelectionPresentation>>,
    pub last_intent: Option<OverlayIntent>,
    parked: bool,
    recording_available: bool,
    recording_countdown: u8,
    intent_sender: Option<Sender<UiIntent>>,
    drag_origin: Option<Selection<DocumentPx>>,
    region_drag_start: Option<(f64, f64)>,
    drag_origin_visible: bool,
}

impl Default for OverlayState {
    fn default() -> Self {
        let display = OverlayDisplay::headless(0, 0.0);
        Self::new(
            display.clone(),
            Arc::new(Mutex::new(SharedSelectionPresentation::for_displays(&[
                display,
            ]))),
        )
    }
}

impl OverlayState {
    pub fn new(display: OverlayDisplay, shared: Arc<Mutex<SharedSelectionPresentation>>) -> Self {
        Self {
            display,
            frozen_image: None,
            frozen_pixels: None,
            frozen_windows: Vec::new(),
            hovered_window: None,
            media: CaptureMode::Image,
            mode: OverlayMode::Region,
            shared,
            last_intent: None,
            parked: false,
            recording_available: false,
            recording_countdown: 0,
            intent_sender: None,
            drag_origin: None,
            region_drag_start: None,
            drag_origin_visible: false,
        }
    }

    #[must_use]
    pub fn with_frozen_image(mut self, metadata: FrozenImageMetadata, pixels: Pixels) -> Self {
        self.frozen_image = Some(metadata);
        self.frozen_pixels = Some(pixels);
        self
    }

    #[must_use]
    pub fn with_intent_sender(mut self, sender: Sender<UiIntent>) -> Self {
        self.intent_sender = Some(sender);
        self
    }

    /// Opt into a functioning video path supplied by the desktop host.
    #[must_use]
    pub fn with_recording_available(mut self) -> Self {
        self.set_recording_available(true);
        self
    }

    /// Updates capability for a new selector session without emitting another intent.
    pub fn set_recording_available(&mut self, available: bool) {
        self.recording_available = available;
        if !available && self.media == CaptureMode::Video {
            self.media = CaptureMode::Image;
        }
    }

    /// Applies the countdown choice that the broker shares between selector windows.
    pub fn set_recording_countdown(&mut self, seconds: u8) {
        if matches!(seconds, 0 | 3 | 5) {
            self.recording_countdown = seconds;
        }
    }

    pub fn set_frozen_image(&mut self, metadata: FrozenImageMetadata, pixels: Pixels) {
        self.frozen_image = Some(metadata);
        self.frozen_pixels = Some(pixels);
    }

    /// Rebind a reused native selector to the next capture session.
    pub fn start_session(&mut self, shared: Arc<Mutex<SharedSelectionPresentation>>) {
        let index = self.display.index;
        let waker = self.model().wakers.remove(&index);
        self.shared = shared;
        if let Some(waker) = waker {
            self.model().wakers.insert(index, waker);
        }
        self.parked = false;
        self.clear_session_assets();
    }

    /// Clear the retained surface before it is hidden. Windows can expose its last frame on show.
    pub fn park_session(&mut self) {
        self.parked = true;
        self.clear_session_assets();
    }

    fn clear_session_assets(&mut self) {
        self.frozen_image = None;
        self.frozen_pixels = None;
        self.frozen_windows.clear();
        self.hovered_window = None;
        self.drag_origin = None;
        self.region_drag_start = None;
        self.drag_origin_visible = false;
    }

    #[must_use]
    pub fn with_frozen_windows(mut self, windows: Vec<FrozenWindowMetadata>) -> Self {
        self.frozen_windows = windows;
        self
    }

    pub fn set_frozen_windows(&mut self, windows: Vec<FrozenWindowMetadata>) {
        self.frozen_windows = windows;
        self.hovered_window = None;
        self.model().selected_window = None;
    }

    fn model(&self) -> MutexGuard<'_, SharedSelectionPresentation> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&mut self, intent: OverlayIntent) {
        self.last_intent = Some(intent);
        if let Some(sender) = &self.intent_sender {
            let _disconnected = sender.send(UiIntent::Overlay(intent));
        }
    }

    /// Applies broker-owned mode state without emitting another mode intent.
    pub fn apply_mode(&mut self, mode: OverlayMode) {
        self.mode = mode;
        self.drag_origin = None;
        self.region_drag_start = None;
        self.drag_origin_visible = false;
        self.hovered_window = None;
        let mut model = self.model();
        model.active_handle = None;
        if mode != OverlayMode::Window {
            model.selected_window = None;
        }
        if matches!(mode, OverlayMode::Region | OverlayMode::Window) {
            model.selection_visible = false;
        }
    }

    fn choose_mode(&mut self, mode: OverlayMode) {
        if self.media == CaptureMode::Video && mode == OverlayMode::FullDesktop {
            return;
        }
        self.apply_mode(mode);
        if matches!(mode, OverlayMode::Region | OverlayMode::Window) {
            self.model().changed();
        }
        if matches!(mode, OverlayMode::Display | OverlayMode::FullDesktop) {
            let display_bounds = if mode == OverlayMode::FullDesktop {
                self.model().selection.bounds()
            } else {
                self.display.bounds()
            };
            let mut model = self.model();
            let bounds = model.selection.bounds();
            let minimum = model.selection.minimum_size();
            if let Ok(selection) = Selection::new(display_bounds, bounds, minimum) {
                model.selection = selection;
                model.selection_visible = true;
                model.changed();
            }
            drop(model);
        }
        self.emit(OverlayIntent::SetMode(mode));
        if mode == OverlayMode::FullDesktop {
            self.confirm();
        }
    }

    fn choose_media(&mut self, media: CaptureMode) {
        if self.media == media || (media == CaptureMode::Video && !self.recording_available) {
            return;
        }
        self.media = media;
        self.emit(OverlayIntent::SetMedia(media));
    }

    fn cycle_recording_countdown(&mut self) {
        if self.media != CaptureMode::Video || !self.recording_available {
            return;
        }
        self.recording_countdown = match self.recording_countdown {
            0 => 3,
            3 => 5,
            _ => 0,
        };
        self.emit(OverlayIntent::SetRecordingCountdown(
            self.recording_countdown,
        ));
    }

    fn confirm(&mut self) {
        let Some((rect, selected_window)) = ({
            let mut model = self.model();
            let valid = match self.mode {
                OverlayMode::Window => model.selected_window.is_some(),
                OverlayMode::Region | OverlayMode::Display | OverlayMode::FullDesktop => {
                    model.selection_visible
                }
            };
            if valid {
                model.outcome = OverlayOutcome::Confirmed;
                model.notify();
                Some((model.selection.rect(), model.selected_window))
            } else {
                None
            }
        }) else {
            return;
        };
        self.emit(OverlayIntent::Confirm {
            rect,
            window_id: if self.mode == OverlayMode::Window {
                selected_window
            } else {
                None
            },
        });
    }

    fn cancel(&mut self) {
        {
            let mut model = self.model();
            model.outcome = OverlayOutcome::Cancelled;
            model.notify();
        }
        self.emit(OverlayIntent::Cancel);
    }

    fn toggle_help(&mut self) {
        {
            let mut model = self.model();
            model.help_visible = !model.help_visible;
            model.notify();
        }
        self.emit(OverlayIntent::ShowHelp);
    }

    fn begin_drag(&mut self, handle: Option<SelectionHandle>) {
        let selection = self.model().selection;
        self.drag_origin = Some(self.bounded_region(selection));
        self.model().active_handle = handle;
    }

    fn video_region(&self) -> bool {
        self.media == CaptureMode::Video && self.mode == OverlayMode::Region
    }

    fn bounded_region(&self, selection: Selection<DocumentPx>) -> Selection<DocumentPx> {
        if self.video_region() {
            let bounds = self.display.bounds();
            let rect = selection.rect();
            if bounds.intersection(rect) == Some(rect)
                && let Ok(local) = Selection::new(rect, bounds, selection.minimum_size())
            {
                return local;
            }
        }
        selection
    }

    fn desktop_point(&self, drag: &Drag) -> (f64, f64) {
        drag.screen_point().map_or_else(
            || {
                (
                    self.display.x + f64::from(drag.x) * self.display.scale,
                    self.display.y + f64::from(drag.y) * self.display.scale,
                )
            },
            |(x, y)| (f64::from(x), f64::from(y)),
        )
    }

    fn window_at(&self, x: f64, y: f64) -> Option<FrozenWindowMetadata> {
        let point = Point::new(x, y).ok()?;
        self.frozen_windows
            .iter()
            .rev()
            .find(|window| window.rect.contains_point(point))
            .cloned()
    }

    fn pointer_moved(&mut self, x: f32, y: f32) {
        {
            let mut model = self.model();
            if model.active_display != self.display.index {
                model.active_display = self.display.index;
                model.notify();
            }
        }
        if self.mode != OverlayMode::Window {
            if self.hovered_window.take().is_some() {
                self.model().notify();
            }
            return;
        }
        let x = self.display.x + f64::from(x) * self.display.scale;
        let y = self.display.y + f64::from(y) * self.display.scale;
        let next = self.window_at(x, y).map(|window| window.window_id);
        if self.hovered_window != next {
            self.hovered_window = next;
            self.model().notify();
        }
    }

    fn select_window_at(&mut self, x: f64, y: f64) {
        let Some(window) = self.window_at(x, y) else {
            return;
        };
        let mut model = self.model();
        let bounds = model.selection.bounds();
        let minimum = model.selection.minimum_size();
        if let Ok(selection) = Selection::new(window.rect, bounds, minimum) {
            model.selection = selection;
            model.selected_window = Some(window.window_id);
            model.selection_visible = true;
            model.changed();
        }
    }

    fn select_window_by_id(&mut self, window_id: u64) {
        let Some(window) = self
            .frozen_windows
            .iter()
            .find(|window| window.window_id == window_id)
            .cloned()
        else {
            return;
        };
        let mut model = self.model();
        let bounds = model.selection.bounds();
        let minimum = model.selection.minimum_size();
        if let Ok(selection) = Selection::new(window.rect, bounds, minimum) {
            model.selection = selection;
            model.selected_window = Some(window.window_id);
            model.selection_visible = true;
            model.changed();
        }
    }

    fn drag_background(&mut self, drag: &Drag, tx: &mut Tx) {
        tx.instant();
        let current = self.desktop_point(drag);
        match self.mode {
            OverlayMode::Display => {
                if drag.phase == Phase::Down {
                    self.choose_mode(OverlayMode::Display);
                }
                if drag.phase == Phase::Up && !drag.cancelled() {
                    self.confirm();
                }
            }
            OverlayMode::Window => {
                if drag.phase == Phase::Down || drag.phase == Phase::Up {
                    self.select_window_at(current.0, current.1);
                }
                if drag.phase == Phase::Up && !drag.cancelled() {
                    self.confirm();
                }
            }
            OverlayMode::Region => {
                if drag.phase == Phase::Down {
                    self.region_drag_start = Some(current);
                    let (selection, selection_visible) = {
                        let model = self.model();
                        (model.selection, model.selection_visible)
                    };
                    self.drag_origin = Some(selection);
                    self.drag_origin_visible = selection_visible;
                }
                let Some(start) = self.region_drag_start else {
                    return;
                };
                if drag.phase == Phase::Up && drag.cancelled() {
                    if let Some(origin) = self.drag_origin {
                        let mut model = self.model();
                        model.selection = origin;
                        model.selection_visible = self.drag_origin_visible;
                        model.changed();
                    }
                } else {
                    let selection = self.model().selection;
                    let bounds = if self.video_region() {
                        self.display.bounds()
                    } else {
                        selection.bounds()
                    };
                    let minimum = selection.minimum_size();
                    let rect = drag_rect(start, current, bounds, minimum);
                    if let Ok(selection) = Selection::new(rect, selection.bounds(), minimum) {
                        let mut model = self.model();
                        model.selection = selection;
                        model.selection_visible = true;
                        model.active_handle = Some(SelectionHandle::SouthEast);
                        model.changed();
                    }
                }
                if drag.phase == Phase::Up {
                    self.region_drag_start = None;
                    self.drag_origin = None;
                    self.drag_origin_visible = false;
                    if !drag.cancelled() && !self.video_region() {
                        self.confirm();
                    }
                }
            }
            OverlayMode::FullDesktop => {}
        }
    }

    fn drag_selection(&mut self, drag: &Drag) {
        if drag.phase == Phase::Down {
            self.begin_drag(None);
        }
        let Some(origin) = self.drag_origin else {
            return;
        };
        let mut next = origin;
        if !(drag.phase == Phase::Up && drag.cancelled()) {
            let delta = Vector::new(
                f64::from(drag.dx) * self.display.scale,
                f64::from(drag.dy) * self.display.scale,
            )
            .expect("Rune drag deltas are finite");
            next.move_by(delta);
        }
        self.model().update_region(next);
        if drag.phase == Phase::Up {
            self.drag_origin = None;
        }
    }

    fn drag_handle(&mut self, handle: SelectionHandle, drag: &Drag, tx: &Tx) {
        if drag.phase == Phase::Down {
            self.begin_drag(Some(handle));
        }
        let Some(origin) = self.drag_origin else {
            return;
        };
        let mut next = origin;
        if !(drag.phase == Phase::Up && drag.cancelled()) {
            let delta = Vector::new(
                f64::from(drag.dx) * self.display.scale,
                f64::from(drag.dy) * self.display.scale,
            )
            .expect("Rune drag deltas are finite");
            let mods = tx.mods();
            next.resize_by(
                handle,
                delta,
                ResizeConstraints {
                    lock_aspect: mods.shift,
                    from_center: mods.alt,
                },
            );
        }
        self.model().update_region(next);
        if drag.phase == Phase::Up {
            self.drag_origin = None;
        }
    }

    fn key(&mut self, event: &KeyEvent) -> bool {
        match event.key {
            Key::Enter => {
                self.confirm();
                true
            }
            Key::Escape => {
                self.cancel();
                true
            }
            Key::Text(ref value) if value == "?" => {
                self.toggle_help();
                true
            }
            Key::Text(ref value) if value == "1" => {
                self.choose_mode(OverlayMode::Region);
                true
            }
            Key::Text(ref value) if value == "2" => {
                self.choose_mode(OverlayMode::Window);
                true
            }
            Key::Text(ref value) if value == "3" => {
                self.choose_mode(OverlayMode::Display);
                true
            }
            Key::Text(ref value) if value == "4" => {
                self.choose_mode(OverlayMode::FullDesktop);
                true
            }
            Key::Left | Key::Right | Key::Up | Key::Down => {
                let direction = match event.key {
                    Key::Left => Direction::Left,
                    Key::Right => Direction::Right,
                    Key::Up => Direction::Up,
                    Key::Down => Direction::Down,
                    _ => unreachable!(),
                };
                let amount = if event.mods.shift { 10.0 } else { 1.0 } * self.display.scale;
                let mut model = self.model();
                let mut next = self.bounded_region(model.selection);
                if event.mods.alt {
                    let handle = model.active_handle.unwrap_or(SelectionHandle::SouthEast);
                    next.nudge_handle(handle, direction, amount, ResizeConstraints::default())
                } else {
                    next.nudge(direction, amount)
                }
                .expect("fixed nudge amount is valid");
                model.update_region(next);
                true
            }
            _ => false,
        }
    }

    fn handle_key(&mut self, handle: SelectionHandle, event: &KeyEvent) -> bool {
        if matches!(event.key, Key::Enter | Key::Escape) {
            return self.key(event);
        }
        let direction = match event.key {
            Key::Left => Direction::Left,
            Key::Right => Direction::Right,
            Key::Up => Direction::Up,
            Key::Down => Direction::Down,
            _ => return false,
        };
        let amount = if event.mods.shift { 10.0 } else { 1.0 } * self.display.scale;
        let mut model = self.model();
        model.active_handle = Some(handle);
        let mut next = self.bounded_region(model.selection);
        next.nudge_handle(
            handle,
            direction,
            amount,
            ResizeConstraints {
                lock_aspect: false,
                from_center: event.mods.alt,
            },
        )
        .expect("fixed nudge amount is valid");
        model.update_region(next);
        true
    }
}

pub fn shared_selection_for_displays(
    displays: &[OverlayDisplay],
) -> Arc<Mutex<SharedSelectionPresentation>> {
    Arc::new(Mutex::new(SharedSelectionPresentation::for_displays(
        displays,
    )))
}

fn virtual_bounds(displays: &[OverlayDisplay]) -> DocumentRect {
    if displays.is_empty() {
        return DocumentRect::from_xywh(0.0, 0.0, 800.0, 600.0).expect("headless bounds are valid");
    }
    let left = displays
        .iter()
        .map(|display| display.x)
        .fold(f64::INFINITY, f64::min);
    let top = displays
        .iter()
        .map(|display| display.y)
        .fold(f64::INFINITY, f64::min);
    let right = displays
        .iter()
        .map(|display| display.x + display.width)
        .fold(f64::NEG_INFINITY, f64::max);
    let bottom = displays
        .iter()
        .map(|display| display.y + display.height)
        .fold(f64::NEG_INFINITY, f64::max);
    DocumentRect::from_xywh(left, top, right - left, bottom - top)
        .expect("display union is finite and non-empty")
}

fn drag_rect(
    start: (f64, f64),
    current: (f64, f64),
    bounds: DocumentRect,
    minimum: Size<DocumentPx>,
) -> DocumentRect {
    let start_x = start.0.clamp(bounds.left(), bounds.right());
    let start_y = start.1.clamp(bounds.top(), bounds.bottom());
    let current_x = current.0.clamp(bounds.left(), bounds.right());
    let current_y = current.1.clamp(bounds.top(), bounds.bottom());
    let (mut left, mut right) = if start_x <= current_x {
        (start_x, current_x)
    } else {
        (current_x, start_x)
    };
    let (mut top, mut bottom) = if start_y <= current_y {
        (start_y, current_y)
    } else {
        (current_y, start_y)
    };
    if right - left < minimum.width() {
        if current_x >= start_x {
            right = (left + minimum.width()).min(bounds.right());
            left = right - minimum.width();
        } else {
            left = (right - minimum.width()).max(bounds.left());
            right = left + minimum.width();
        }
    }
    if bottom - top < minimum.height() {
        if current_y >= start_y {
            bottom = (top + minimum.height()).min(bounds.bottom());
            top = bottom - minimum.height();
        } else {
            top = (bottom - minimum.height()).max(bounds.top());
            bottom = top + minimum.height();
        }
    }
    DocumentRect::from_edges(left, top, right, bottom)
        .expect("clamped drag geometry is finite and ordered")
}

#[allow(clippy::cast_possible_truncation)]
fn ui_scalar(value: f64) -> f32 {
    debug_assert!(value.is_finite() && value.abs() <= f64::from(f32::MAX));
    value as f32
}

fn mode_button(
    state: &OverlayState,
    mode: OverlayMode,
    key: &'static str,
    glyph: ShellIcon,
    width: f32,
) -> El {
    let selected = state.mode == mode;
    command_control(
        key,
        mode.label(),
        format!("{} selection mode ({})", mode.label(), mode.shortcut()),
        glyph,
        selected,
        true,
        Some(width),
        move |state| state.choose_mode(mode),
    )
    .role("radio")
    .checked(selected)
}

fn media_button(
    state: &OverlayState,
    media: CaptureMode,
    key: &'static str,
    label: &'static str,
    glyph: ShellIcon,
) -> El {
    let selected = state.media == media;
    command_control(
        key,
        label,
        format!("{label} capture"),
        glyph,
        selected,
        true,
        None,
        move |state| state.choose_media(media),
    )
    .role("radio")
    .checked(selected)
}

#[allow(clippy::too_many_arguments)]
fn command_control(
    key: &'static str,
    label: &'static str,
    help: impl Into<String>,
    glyph: ShellIcon,
    selected: bool,
    enabled: bool,
    width: Option<f32>,
    on_press: impl Fn(&mut OverlayState) + 'static,
) -> El {
    let tokens = Tokens::dark();
    let ink = if enabled {
        if selected {
            tokens.text_primary
        } else {
            tokens.text_secondary
        }
    } else {
        tokens.text_disabled
    };
    let control_width = width.unwrap_or(COMMAND_CONTROL_WIDTH);
    let content = row()
        .gap(if width.is_some() { 7.0 } else { 0.0 })
        .center_y()
        .child(shell_icon(glyph, ink).size(18.0, 18.0));
    let content = if width.is_some() {
        content.child(text(label).font(type_::LABEL).color(ink))
    } else {
        content
    };
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(help)
        .focusable(enabled)
        .focus_selected(selected)
        .cursor(if enabled {
            Cursor::Pointer
        } else {
            Cursor::NotAllowed
        })
        .size(control_width, COMMAND_CONTROL_HEIGHT)
        .mx(COMMAND_CONTROL_MARGIN_X)
        .center()
        .radius(7.0)
        .fill(if selected {
            tokens.surface_2
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if selected {
                tokens.border_strong
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(tokens.surface_1)
        .press(tokens.surface_3)
        .disabled(!enabled)
        .opacity(if enabled { 1.0 } else { 0.58 })
        .child(content)
        .child(
            el().absolute((control_width - 18.0) / 2.0, COMMAND_CONTROL_HEIGHT - 3.5)
                .size(18.0, 2.5)
                .radius(1.25)
                .fill(if selected {
                    tokens.active_mark
                } else {
                    Color::TRANSPARENT
                })
                .a11y_hidden(),
        )
        .on_press(on_press)
}

fn command_separator(key: &'static str) -> El {
    let tokens = Tokens::dark();
    el().key(key)
        .a11y_hidden()
        .w(1.0)
        .h(24.0)
        .mx(3.0)
        .fill(tokens.border_subtle)
}

fn frozen_image_slot(state: &OverlayState) -> El {
    let label = state.frozen_image.as_ref().map_or_else(
        || format!("Frozen image unavailable for {}", state.display.label),
        |metadata| {
            format!(
                "Frozen image {} from {}, {} by {} pixels",
                metadata.frame_id,
                metadata.source_label,
                metadata.pixel_width,
                metadata.pixel_height
            )
        },
    );
    let slot = el()
        .key("frozen-image-slot")
        .role("img")
        .label(label)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::TRANSPARENT);
    if let Some(pixels) = &state.frozen_pixels {
        slot.pixels_fit(pixels, SurfaceFit::Fill)
    } else {
        slot.a11y_hidden()
    }
}

fn local_rect(display: &OverlayDisplay, rect: DocumentRect) -> (f32, f32, f32, f32) {
    (
        ui_scalar((rect.left() - display.x) / display.scale),
        ui_scalar((rect.top() - display.y) / display.scale),
        ui_scalar(rect.size().width() / display.scale),
        ui_scalar(rect.size().height() / display.scale),
    )
}

fn region_dim_rect(key: &'static str, left: f32, top: f32, width: f32, height: f32) -> El {
    el().key(key)
        .a11y_hidden()
        .absolute(left, top)
        .size(width, height)
        .fill(Color::BLACK.alpha(REGION_DIM_ALPHA))
}

fn region_dimming(state: &OverlayState, model: &SharedSelectionPresentation) -> El {
    if state.mode != OverlayMode::Region {
        return el().a11y_hidden();
    }
    let surface_width = state.display.logical_width();
    let surface_height = state.display.logical_height();
    let mut layer = el()
        .key("overlay-region-dimming")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .size(surface_width, surface_height);
    let Some(intersection) = model
        .selection_visible
        .then(|| model.selection.rect().intersection(state.display.bounds()))
        .flatten()
    else {
        return layer.child(region_dim_rect(
            "overlay-region-dim-full",
            0.0,
            0.0,
            surface_width,
            surface_height,
        ));
    };

    let (left, top, width, height) = local_rect(&state.display, intersection);
    let left = left.clamp(0.0, surface_width);
    let top = top.clamp(0.0, surface_height);
    let right = (left + width).clamp(left, surface_width);
    let bottom = (top + height).clamp(top, surface_height);
    if top > 0.0 {
        layer = layer.child(region_dim_rect(
            "overlay-region-dim-top",
            0.0,
            0.0,
            surface_width,
            top,
        ));
    }
    if bottom < surface_height {
        layer = layer.child(region_dim_rect(
            "overlay-region-dim-bottom",
            0.0,
            bottom,
            surface_width,
            surface_height - bottom,
        ));
    }
    if left > 0.0 {
        layer = layer.child(region_dim_rect(
            "overlay-region-dim-left",
            0.0,
            top,
            left,
            bottom - top,
        ));
    }
    if right < surface_width {
        layer = layer.child(region_dim_rect(
            "overlay-region-dim-right",
            right,
            top,
            surface_width - right,
            bottom - top,
        ));
    }
    layer
}

fn window_candidates(state: &OverlayState) -> El {
    if state.mode != OverlayMode::Window {
        return el().key("window-candidates").a11y_hidden();
    }
    let mut layer = el()
        .key("window-candidates")
        .role("group")
        .label("Selectable windows")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_pointer_move_local(|state: &mut OverlayState, point, _| {
            state.pointer_moved(point.x, point.y);
        })
        .on_press(|state: &mut OverlayState| {
            if let Some(window_id) = state.hovered_window {
                state.select_window_by_id(window_id);
            }
        });
    for window in &state.frozen_windows {
        let (left, top, width, height) = local_rect(&state.display, window.rect);
        let selected = state.hovered_window == Some(window.window_id);
        let id = window.window_id;
        layer = layer.child(
            el().key(format!("window-candidate-{id}"))
                .raise()
                .role("button")
                .label(format!("Select window {}", window.label))
                .focusable(true)
                .absolute(left, top)
                .size(width, height)
                .hit()
                .fill(if selected {
                    ACCENT.alpha(0.12)
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    if selected { 2.0 } else { 1.0 },
                    if selected {
                        ACCENT
                    } else {
                        Color::WHITE.alpha(0.26)
                    },
                )
                .cursor(Cursor::Pointer)
                .on_hover(move |state: &mut OverlayState| {
                    state.hovered_window = Some(id);
                })
                .on_press(move |state: &mut OverlayState| {
                    state.select_window_by_id(id);
                    state.confirm();
                }),
        );
    }
    layer
}

fn handle_position(handle: SelectionHandle, width: f32, height: f32) -> (f32, f32) {
    let half = HANDLE_SIZE / 2.0;
    match handle {
        SelectionHandle::NorthWest => (-half, -half),
        SelectionHandle::North => (width / 2.0 - half, -half),
        SelectionHandle::NorthEast => (width - half, -half),
        SelectionHandle::East => (width - half, height / 2.0 - half),
        SelectionHandle::SouthEast => (width - half, height - half),
        SelectionHandle::South => (width / 2.0 - half, height - half),
        SelectionHandle::SouthWest => (-half, height - half),
        SelectionHandle::West => (-half, height / 2.0 - half),
    }
}

fn handle_key(handle: SelectionHandle) -> &'static str {
    match handle {
        SelectionHandle::NorthWest => "overlay-handle-north-west",
        SelectionHandle::North => "overlay-handle-north",
        SelectionHandle::NorthEast => "overlay-handle-north-east",
        SelectionHandle::East => "overlay-handle-east",
        SelectionHandle::SouthEast => "overlay-handle-south-east",
        SelectionHandle::South => "overlay-handle-south",
        SelectionHandle::SouthWest => "overlay-handle-south-west",
        SelectionHandle::West => "overlay-handle-west",
    }
}

fn handle_label(handle: SelectionHandle) -> &'static str {
    match handle {
        SelectionHandle::NorthWest => "North-west resize handle",
        SelectionHandle::North => "North resize handle",
        SelectionHandle::NorthEast => "North-east resize handle",
        SelectionHandle::East => "East resize handle",
        SelectionHandle::SouthEast => "South-east resize handle",
        SelectionHandle::South => "South resize handle",
        SelectionHandle::SouthWest => "South-west resize handle",
        SelectionHandle::West => "West resize handle",
    }
}

fn resize_handle(handle: SelectionHandle, width: f32, height: f32) -> El {
    let (x, y) = handle_position(handle, width, height);
    el().key(handle_key(handle))
        .role("button")
        .label(handle_label(handle))
        .focusable(true)
        .absolute(x, y)
        .size(HANDLE_SIZE, HANDLE_SIZE)
        .fill(Color::TRANSPARENT)
        .cursor(Cursor::Move)
        .child(
            el().absolute(4.0, 4.0)
                .size(4.0, 4.0)
                .radius(2.0)
                .fill(Color::WHITE)
                .border(1.0, ACCENT)
                .a11y_hidden(),
        )
        .on_press(move |state: &mut OverlayState| {
            state.model().active_handle = Some(handle);
        })
        .on_key(move |state: &mut OverlayState, event, _| state.handle_key(handle, event))
        .on_drag(move |state: &mut OverlayState, drag, tx| state.drag_handle(handle, drag, tx))
}

// Reuse two tiny atlas tiles for every selector frame, including when a large area is dragged.
// Geometry changes only translate and clip the tiles.
fn recording_frame(width: f32, height: f32) -> El {
    const DOT: f32 = 2.0;
    const TILE: f32 = 768.0;
    static TILES: OnceLock<(Pixels, Pixels)> = OnceLock::new();
    let (horizontal, vertical) = TILES.get_or_init(|| {
        (
            recording_dot_tile(768, 2, true),
            recording_dot_tile(2, 768, false),
        )
    });
    let mut frame = el()
        .key("overlay-recording-frame")
        .absolute(0.0, 0.0)
        .size(width, height)
        .clip_rounded(0.0)
        .a11y_hidden();
    for (horizontal_edge, length, offsets, tile) in [
        (true, width, [0.0, height - DOT], horizontal),
        (false, height, [0.0, width - DOT], vertical),
    ] {
        let mut position = 0.0;
        while position < length {
            for offset in offsets {
                let [x, y, w, h] = if horizontal_edge {
                    [position, offset, TILE, DOT]
                } else {
                    [offset, position, DOT, TILE]
                };
                frame = frame.child(
                    el().absolute(x, y)
                        .size(w, h)
                        .pixels_fit(tile, SurfaceFit::Fill)
                        .a11y_hidden(),
                );
            }
            position += TILE;
        }
    }
    frame
}

fn recording_dot_tile(width: u32, height: u32, horizontal: bool) -> Pixels {
    let rgba = (0..height)
        .flat_map(|y| (0..width).map(move |x| if horizontal { x } else { y }))
        .flat_map(|offset| {
            if offset % 6 < 2 {
                RECORDING_RED
            } else {
                [0; 4]
            }
        })
        .collect();
    let tile = Pixels::new();
    tile.set(width, height, rgba);
    tile
}

fn recording_drag_edges(mut selection: El, width: f32, height: f32) -> El {
    const HIT: f32 = 10.0;
    const HALF: f32 = HIT / 2.0;
    for (edge, [x, y, w, h]) in [
        ("top", [0.0, -HALF, width, HIT]),
        ("bottom", [0.0, height - HALF, width, HIT]),
        ("left", [-HALF, 0.0, HIT, height]),
        ("right", [width - HALF, 0.0, HIT, height]),
    ] {
        selection = selection.child(
            el().key(format!("overlay-recording-edge-{edge}"))
                .absolute(x, y)
                .size(w, h)
                .cursor(Cursor::Move)
                .hit()
                .a11y_hidden()
                .on_drag(|state: &mut OverlayState, drag, tx| {
                    tx.instant();
                    state.drag_selection(drag);
                }),
        );
    }
    selection
}

fn selection_visual(state: &OverlayState, model: &SharedSelectionPresentation) -> El {
    let rect = model.selection.rect();
    let (left, top, width, height) = local_rect(&state.display, rect);
    let position = format!(
        "{:.0}, {:.0}  ·  {:.0} × {:.0}",
        rect.left(),
        rect.top(),
        rect.size().width(),
        rect.size().height()
    );
    let mut selection = el()
        .key("overlay-selection")
        .role("group")
        .label(format!("Editable capture region at {position} pixels"))
        .focusable(true)
        .absolute(left, top)
        .size(width, height)
        .on_key(|state: &mut OverlayState, event, _| state.key(event))
        .on_double_press(OverlayState::confirm);
    if state.media == CaptureMode::Video {
        selection = selection.child(recording_frame(width, height));
        if state.video_region() {
            selection = recording_drag_edges(selection, width, height);
        }
    } else {
        selection = selection
            .border(2.0, ACCENT)
            .cursor(Cursor::Move)
            .on_drag(|state: &mut OverlayState, drag, _| state.drag_selection(drag))
            .child(
                el().a11y_hidden()
                    .absolute(2.0, 2.0)
                    .size((width - 4.0).max(0.0), (height - 4.0).max(0.0))
                    .border(1.0, Color::WHITE.alpha(0.48)),
            );
    }
    selection = selection.child(
        row()
            .key("overlay-selection-size")
            .role("status")
            .label(format!("Selection position and size {position}"))
            .absolute(10.0, 10.0)
            .h(25.0)
            .px(9.0)
            .center_y()
            .radius(6.0)
            .fill(PANEL)
            .child(text(position).font(type_::LABEL).color(TEXT)),
    );
    for handle in [
        SelectionHandle::NorthWest,
        SelectionHandle::NorthEast,
        SelectionHandle::SouthEast,
        SelectionHandle::SouthWest,
    ] {
        selection = selection.child(resize_handle(handle, width, height));
    }
    selection
}

fn video_controls(state: &OverlayState) -> (El, Option<El>) {
    let recording = state.recording_available && state.media == CaptureMode::Video;
    let video = command_control(
        "overlay-media-video",
        if state.recording_available {
            "Video"
        } else {
            "Video soon"
        },
        if state.recording_available {
            "Video capture"
        } else {
            "Video recording is unavailable in this build"
        },
        ShellIcon::ScreenRec,
        recording,
        state.recording_available,
        (!recording).then_some(VIDEO_SOON_WIDTH),
        |state| state.choose_media(CaptureMode::Video),
    )
    .role("radio")
    .checked(recording);
    let countdown = recording.then(|| {
        let label = match state.recording_countdown {
            3 => "3 s",
            5 => "5 s",
            _ => "Off",
        };
        command_control(
            "overlay-recording-countdown",
            label,
            "Cycle recording countdown between Off, 3 seconds, and 5 seconds",
            ShellIcon::History,
            false,
            true,
            Some(COUNTDOWN_CONTROL_WIDTH),
            OverlayState::cycle_recording_countdown,
        )
        .label(format!("Recording countdown: {label}"))
    });
    (video, countdown)
}

fn selection_control(video_region: bool, selection_visible: bool, record_width: Option<f32>) -> El {
    if video_region {
        command_control(
            "overlay-start-recording",
            "Record",
            if selection_visible {
                "Drag the dotted edge to move the region. Enter starts recording."
            } else {
                "Draw a region to record"
            },
            ShellIcon::ScreenRec,
            selection_visible,
            selection_visible,
            record_width,
            OverlayState::confirm,
        )
    } else {
        command_control(
            "overlay-text-select",
            "Text select unavailable",
            "Text selection with OCR is coming soon",
            ShellIcon::TextSelect,
            false,
            false,
            None,
            |_| {},
        )
    }
}

fn command_bar(state: &OverlayState, active_display: usize, selection_visible: bool) -> El {
    if active_display != state.display.index {
        return el().key("overlay-command-bar-inactive").a11y_hidden();
    }
    let tokens = Tokens::dark();
    let labeled_record_width = 86.0;
    let wide_bar = COMMAND_BAR_WIDTH + labeled_record_width - COMMAND_CONTROL_WIDTH;
    let record_width = (state.video_region() && state.display.logical_width() >= wide_bar + 24.0)
        .then_some(labeled_record_width);
    let width = record_width.map_or(COMMAND_BAR_WIDTH, |_| wide_bar);
    let left = ((state.display.logical_width() - width) / 2.0).max(12.0);
    let (video, countdown) = video_controls(state);
    row()
        .raise()
        .key("overlay-command-bar")
        .role("toolbar")
        .label("ReClip capture controls")
        .absolute(left, 16.0)
        .size(width, COMMAND_BAR_HEIGHT)
        .px(6.0)
        .gap(COMMAND_BAR_GAP)
        .center_y()
        .radius(10.0)
        .fill(tokens.bar_bg.alpha(0.97))
        .border(1.0, tokens.border_strong)
        .shadow(0.0, 16.0, tokens.shadow)
        .child(
            row()
                .key("overlay-media-controls")
                .instant_changes()
                .gap(COMMAND_BAR_GAP)
                .center_y()
                .child(media_button(
                    state,
                    CaptureMode::Image,
                    "overlay-media-image",
                    "Photo",
                    ShellIcon::Photo,
                ))
                .child(video)
                .children(countdown),
        )
        .child(command_separator("overlay-divider-media"))
        .child(mode_button(
            state,
            OverlayMode::Region,
            "overlay-mode-region",
            ShellIcon::Region,
            86.0,
        ))
        .child(mode_button(
            state,
            OverlayMode::Window,
            "overlay-mode-window",
            ShellIcon::Window,
            90.0,
        ))
        .child(mode_button(
            state,
            OverlayMode::Display,
            "overlay-mode-display",
            ShellIcon::Display,
            90.0,
        ))
        .child(command_separator("overlay-divider-text-select"))
        .child(selection_control(
            state.video_region(),
            selection_visible,
            record_width,
        ))
        .child(command_separator("overlay-divider-close"))
        .child(command_control(
            "overlay-cancel",
            "Close capture selector",
            "Close capture selector (Escape)",
            ShellIcon::Cancel,
            false,
            true,
            None,
            OverlayState::cancel,
        ))
}

fn help_panel(state: &OverlayState) -> El {
    col()
        .raise()
        .key("overlay-keyboard-help")
        .role("note")
        .label("Selection keyboard help")
        .absolute(state.display.logical_width() - 286.0, 18.0)
        .w(268.0)
        .padding(13.0)
        .gap(7.0)
        .radius(9.0)
        .fill(PANEL)
        .border(1.0, Color::WHITE.alpha(0.16))
        .child(text("Keyboard controls").font(type_::TITLE).color(TEXT))
        .child(
            text("1 region · 2 window · 3 display\nArrows move · Shift moves 10 px\nAlt + arrows resize\nEnter captures · Esc cancels")
                .font(type_::LABEL)
                .color(MUTED),
        )
}

pub fn view(state: &OverlayState, cx: &mut Cx<OverlayState>) -> El {
    if state.parked {
        return el().key("overlay-parked").w_full().h_full().a11y_hidden();
    }
    cx.foreground(TEXT);
    cx.focus_ring(2.0, 2.0, ACCENT);
    cx.web_focus();
    let model = state.model();
    let selection_visible = model.selection_visible;
    let selection_intersects_display = model
        .selection
        .rect()
        .intersection(state.display.bounds())
        .is_some();
    let active_display = model.active_display;
    let help_visible = model.help_visible;
    let selection_layer =
        if !selection_visible || !selection_intersects_display || state.mode == OverlayMode::Window
        {
            // Window candidates provide their own exact outlines and hit regions. Keeping the
            // region handles above them would intercept clicks on overlapping windows.
            el().key("overlay-window-selection-placeholder")
                .a11y_hidden()
        } else {
            selection_visual(state, &model)
        };
    let mut root = el()
        .key("overlay-root")
        .role("application")
        .label(format!(
            "ReClip capture overlay on {} in {} mode",
            state.display.label,
            state.mode.label()
        ))
        .w_full()
        .h_full()
        .hit()
        .clip_rounded(0.0)
        .on_pointer_move_local(|state: &mut OverlayState, point, _| {
            state.pointer_moved(point.x, point.y);
        })
        .on_drag(|state: &mut OverlayState, drag, tx| state.drag_background(drag, tx))
        .child(frozen_image_slot(state))
        .child(region_dimming(state, &model))
        .child(window_candidates(state))
        .child(selection_layer)
        .child(command_bar(state, active_display, selection_visible));
    drop(model);
    if help_visible {
        root = root.child(help_panel(state));
    }
    root
}

fn overlay_key(state: &mut OverlayState, event: &KeyEvent, _: &mut Tx) -> bool {
    !state.parked && state.key(event)
}

fn overlay_setup(state: &mut OverlayState, waker: Waker) {
    let index = state.display.index;
    state.model().wakers.insert(index, waker);
}

pub const SELECTOR_WINDOW_TITLE: &str = "ReClip capture overlay";

/// Builds a native transparent selector surface for one display.
///
/// Rune's dedicated overlay host creates the Windows HWND with no-redirection transparency at
/// creation time. A regular transparent `WindowSpec` cannot acquire that contract later, and can
/// otherwise appear as an opaque grey window on some Windows/GPU combinations.
pub fn configured_overlay(display: &rune::Display) -> ConfiguredOverlay<OverlayState> {
    let target = display
        .id
        .clone()
        .map_or(DisplayTarget::Primary, DisplayTarget::Id);
    let [_, _, width, height] = display.native_bounds();
    let scale = display.scale.max(0.1);
    let logical_size = (ui_scalar(width / scale), ui_scalar(height / scale));
    let mut spec = OverlaySpec::new(SELECTOR_WINDOW_TITLE, logical_size, view);
    spec.interactive = true;
    spec.options(OverlayOptions {
        placement: Some(OverlayPlacement::FullScreen),
        display: target,
        level: OverlayLevel::AboveOverlays,
        exclude_from_capture: true,
        keys: KeyPolicy::OnDemand,
        input: OverlayInput::All,
        prewarm: false,
        ..OverlayOptions::default()
    })
    .on_key(overlay_key)
    .setup(overlay_setup)
    .release_gpu_when_hidden()
}

pub fn app_spec() -> AppSpec<OverlayState> {
    AppSpec {
        setup: Some(overlay_setup),
        on_key: Some(overlay_key),
        ..AppSpec::new(
            "ReClip capture overlay",
            (800.0, 600.0),
            OverlayState::default,
            view,
        )
    }
}

/// Opens one Rune overlay per display, sharing one virtual-desktop selection model.
pub fn run() {
    rune::run_windows(|displays| {
        let presentations: Vec<_> = displays
            .iter()
            .enumerate()
            .map(|(index, display)| OverlayDisplay::from_rune(index, display))
            .collect();
        let shared = shared_selection_for_displays(&presentations);
        let mut app = rune::App::new(app_spec()).windowless().keep_running();
        let mut handles = Vec::with_capacity(displays.len());
        for (index, display) in displays.iter().enumerate() {
            let state = OverlayState::new(presentations[index].clone(), shared.clone());
            let handle = app.overlay(configured_overlay(display), state);
            handle.show();
            handles.push(handle);
        }
        if let Some(primary) = handles.first() {
            primary.request_keys();
        }
        vec![WindowSpec::from_app("capture-overlay-host", app)]
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Display, Env, Runtime};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn runtime(state: OverlayState) -> Runtime<OverlayState> {
        let mut runtime = Runtime::new(state, view, (800.0, 600.0), Env::new(true, 1.0));
        runtime.on_key = Some(overlay_key);
        runtime.frame(0.0);
        runtime
    }

    fn click(runtime: &mut Runtime<OverlayState>, key: &str) {
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("missing keyed control {key}"));
        runtime.pointer_move(x, y);
        runtime.frame(0.0);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
    }

    fn element_rect(runtime: &Runtime<OverlayState>, key: &str) -> [f32; 4] {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing command element {key}"))
            .rect
    }

    fn assert_compact_command_bar_geometry(runtime: &Runtime<OverlayState>) {
        assert_eq!(
            element_rect(runtime, "overlay-command-bar"),
            [128.0, 16.0, COMMAND_BAR_WIDTH, COMMAND_BAR_HEIGHT]
        );
        for key in [
            "overlay-media-image",
            "overlay-media-video",
            "overlay-mode-region",
            "overlay-mode-window",
            "overlay-mode-display",
            "overlay-text-select",
            "overlay-cancel",
        ] {
            let rect = element_rect(runtime, key);
            assert_eq!(rect[1], 23.0, "{key} must be vertically centered");
            assert_eq!(rect[3], COMMAND_CONTROL_HEIGHT);
        }
        for key in [
            "overlay-media-image",
            "overlay-text-select",
            "overlay-cancel",
        ] {
            assert_eq!(element_rect(runtime, key)[2], COMMAND_CONTROL_WIDTH);
        }
        assert_eq!(
            element_rect(runtime, "overlay-media-video")[2],
            VIDEO_SOON_WIDTH
        );
        for (left_key, right_key) in [
            ("overlay-media-image", "overlay-media-video"),
            ("overlay-mode-region", "overlay-mode-window"),
            ("overlay-mode-window", "overlay-mode-display"),
        ] {
            let left = element_rect(runtime, left_key);
            let right = element_rect(runtime, right_key);
            assert_eq!(
                right[0] - (left[0] + left[2]),
                COMMAND_BAR_GAP + COMMAND_CONTROL_MARGIN_X * 2.0,
                "{left_key} and {right_key} hover surfaces must stay visually separated"
            );
        }
    }

    #[test]
    fn selector_uses_a_full_screen_transparent_native_overlay() {
        let configured = configured_overlay(&Display {
            id: None,
            name: Some("Test display".to_owned()),
            position: (0, 0),
            size: (1920, 1080),
            scale: 1.5,
            primary: true,
        });

        assert_eq!(configured.spec.size, (1280.0, 720.0));
        assert!(configured.spec.interactive);
        assert_eq!(
            configured.options.placement,
            Some(OverlayPlacement::FullScreen)
        );
        assert_eq!(configured.options.input, OverlayInput::All);
        assert_eq!(configured.options.keys, KeyPolicy::OnDemand);
        assert!(configured.options.exclude_from_capture);
        assert!(!configured.options.prewarm);
    }

    #[test]
    fn overlay_exposes_one_compact_toolbar_and_subtle_corner_handles() {
        let pixels = Pixels::new();
        pixels.set(2, 2, vec![64; 16]);
        let state = OverlayState::default().with_frozen_image(
            FrozenImageMetadata::new(42, 800, 600, "Primary display"),
            pixels,
        );
        state.model().selection_visible = true;
        let runtime = runtime(state);
        for key in [
            "frozen-image-slot",
            "overlay-command-bar",
            "overlay-media-image",
            "overlay-media-video",
            "overlay-mode-region",
            "overlay-mode-window",
            "overlay-mode-display",
            "overlay-text-select",
            "overlay-handle-north-west",
            "overlay-handle-north-east",
            "overlay-handle-south-east",
            "overlay-handle-south-west",
            "overlay-cancel",
        ] {
            assert!(runtime.find(key).is_some(), "missing {key}");
        }
        for removed in [
            "overlay-actions",
            "overlay-confirm",
            "overlay-handle-north",
            "overlay-handle-east",
            "overlay-handle-south",
            "overlay-handle-west",
            "overlay-mode-desktop",
        ] {
            assert!(runtime.find(removed).is_none(), "unexpected {removed}");
        }
        let accessibility = runtime.a11y_json();
        assert!(accessibility.contains("Frozen image 42"));
        assert!(accessibility.contains("Editable capture region"));
        assert!(accessibility.contains("Text select unavailable"));
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("disabled")
        );
        assert_compact_command_bar_geometry(&runtime);
    }

    #[test]
    fn region_armed_state_dims_the_entire_display_at_nine_percent() {
        let runtime = runtime(OverlayState::default());
        let full_dim = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("overlay-region-dim-full"))
            .expect("full Region dim");

        assert_eq!(full_dim.rect, [0.0, 0.0, 800.0, 600.0]);
        assert_eq!(full_dim.fill, Color::BLACK.alpha(REGION_DIM_ALPHA));
        assert!(runtime.find("overlay-command-bar").is_some());
        assert!(runtime.find("overlay-selection").is_none());
        assert!(!runtime.a11y_json().contains("overlay-region-dimming"));
    }

    #[test]
    fn region_cutout_clips_across_negative_origin_and_mixed_dpi_displays() {
        let left = OverlayDisplay {
            index: 0,
            label: "Left display".to_owned(),
            x: -1200.0,
            y: 0.0,
            width: 1200.0,
            height: 900.0,
            scale: 1.5,
            primary: false,
        };
        let right = OverlayDisplay {
            index: 1,
            label: "Right display".to_owned(),
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
            scale: 1.0,
            primary: true,
        };
        let shared = shared_selection_for_displays(&[left.clone(), right.clone()]);
        {
            let mut model = shared.lock().unwrap_or_else(PoisonError::into_inner);
            let selection = DocumentRect::from_xywh(-300.0, 150.0, 500.0, 300.0)
                .expect("cross-display selection");
            model.selection = Selection::new(
                selection,
                model.selection.bounds(),
                model.selection.minimum_size(),
            )
            .expect("selection within virtual desktop");
            model.selection_visible = true;
        }

        let left_runtime = runtime(OverlayState::new(left, shared.clone()));
        assert_eq!(
            element_rect(&left_runtime, "overlay-region-dim-top"),
            [0.0, 0.0, 800.0, 100.0]
        );
        assert_eq!(
            element_rect(&left_runtime, "overlay-region-dim-bottom"),
            [0.0, 300.0, 800.0, 300.0]
        );
        assert_eq!(
            element_rect(&left_runtime, "overlay-region-dim-left"),
            [0.0, 100.0, 600.0, 200.0]
        );
        assert!(left_runtime.find("overlay-region-dim-right").is_none());
        assert!(left_runtime.find("overlay-region-dim-full").is_none());

        let right_runtime = runtime(OverlayState::new(right, shared));
        assert_eq!(
            element_rect(&right_runtime, "overlay-region-dim-top"),
            [0.0, 0.0, 800.0, 150.0]
        );
        assert_eq!(
            element_rect(&right_runtime, "overlay-region-dim-bottom"),
            [0.0, 450.0, 800.0, 150.0]
        );
        assert_eq!(
            element_rect(&right_runtime, "overlay-region-dim-right"),
            [200.0, 150.0, 600.0, 300.0]
        );
        assert!(right_runtime.find("overlay-region-dim-left").is_none());
        assert!(right_runtime.find("overlay-region-dim-full").is_none());
    }

    #[test]
    fn region_selection_on_one_display_keeps_other_displays_fully_dimmed() {
        let displays = [
            OverlayDisplay::headless(0, 0.0),
            OverlayDisplay::headless(1, 800.0),
        ];
        let shared = shared_selection_for_displays(&displays);
        {
            let mut model = shared.lock().unwrap_or_else(PoisonError::into_inner);
            let selection = DocumentRect::from_xywh(120.0, 90.0, 360.0, 240.0)
                .expect("single-display selection");
            let bounds = model.selection.bounds();
            let minimum = model.selection.minimum_size();
            model.selection =
                Selection::new(selection, bounds, minimum).expect("selection within display");
            model.selection_visible = true;
        }

        let selected_runtime = runtime(OverlayState::new(displays[0].clone(), shared.clone()));
        assert!(selected_runtime.find("overlay-region-dim-full").is_none());
        assert!(selected_runtime.find("overlay-region-dim-top").is_some());

        let other_runtime = runtime(OverlayState::new(displays[1].clone(), shared));
        assert_eq!(
            element_rect(&other_runtime, "overlay-region-dim-full"),
            [0.0, 0.0, 800.0, 600.0]
        );
        assert!(other_runtime.find("overlay-selection").is_none());
    }

    #[test]
    fn mode_changes_remove_region_dimming_and_clear_region_gestures() {
        let base = OverlayState::default();
        let selection = base.model().selection;
        let mut state = OverlayState {
            region_drag_start: Some((40.0, 50.0)),
            drag_origin: Some(selection),
            drag_origin_visible: true,
            ..base
        };
        state.model().active_handle = Some(SelectionHandle::SouthEast);
        state.last_intent = None;

        state.apply_mode(OverlayMode::Window);
        assert_eq!(state.mode, OverlayMode::Window);
        assert_eq!(state.region_drag_start, None);
        assert_eq!(state.drag_origin, None);
        assert!(!state.drag_origin_visible);
        assert_eq!(state.model().active_handle, None);
        assert_eq!(
            state.last_intent, None,
            "broker mode application must not emit"
        );

        let mut runtime = runtime(state);
        assert!(runtime.find("overlay-region-dimming").is_none());
        click(&mut runtime, "overlay-mode-display");
        assert!(runtime.find("overlay-region-dimming").is_none());
        click(&mut runtime, "overlay-mode-region");
        assert!(runtime.find("overlay-region-dim-full").is_some());
    }

    #[test]
    fn parked_selector_draws_no_old_selection_when_reused() {
        let state = OverlayState::default();
        let display = state.display.clone();
        state.model().selection_visible = true;
        let mut runtime = runtime(state);
        assert!(runtime.find("overlay-selection").is_some());

        runtime.update(|state, tx| {
            state.park_session();
            tx.instant();
        });
        runtime.frame(0.0);
        assert!(runtime.find("overlay-parked").is_some());
        assert!(runtime.find("overlay-selection").is_none());
        assert!(runtime.find("overlay-command-bar").is_none());

        let next = shared_selection_for_displays(&[display]);
        runtime.update(move |state, _| state.start_session(next));
        runtime.frame(0.0);
        assert!(runtime.find("overlay-command-bar").is_some());
        assert!(runtime.find("overlay-region-dim-full").is_some());
        assert!(runtime.find("overlay-selection").is_none());
    }

    #[test]
    fn display_mode_selects_the_current_display_and_emits_intent() {
        let mut runtime = runtime(OverlayState::default());
        click(&mut runtime, "overlay-mode-display");
        assert_eq!(runtime.state.mode, OverlayMode::Display);
        assert_eq!(
            runtime.state.last_intent,
            Some(OverlayIntent::SetMode(OverlayMode::Display))
        );
        assert_eq!(
            runtime.state.model().selection.rect(),
            runtime.state.display.bounds()
        );
    }

    #[test]
    fn command_bar_keeps_photo_available_when_video_is_disabled() {
        let mut runtime = runtime(OverlayState::default());
        let tree = runtime.accessibility_tree();
        let video = tree
            .nodes
            .iter()
            .find(|(_, node)| node.author_id() == Some("overlay-media-video"))
            .expect("unavailable video remains discoverable");
        assert!(video.1.is_disabled());
        click(&mut runtime, "overlay-media-video");
        assert_eq!(runtime.state.media, CaptureMode::Image);
        assert_eq!(runtime.state.last_intent, None);
        click(&mut runtime, "overlay-media-image");
        assert_eq!(runtime.state.media, CaptureMode::Image);
        for (key, mode) in [
            ("overlay-mode-window", OverlayMode::Window),
            ("overlay-mode-display", OverlayMode::Display),
            ("overlay-mode-region", OverlayMode::Region),
        ] {
            click(&mut runtime, key);
            assert_eq!(runtime.state.mode, mode);
        }

        runtime.state.last_intent = None;
        click(&mut runtime, "overlay-text-select");
        assert_eq!(runtime.state.last_intent, None);
    }

    #[test]
    fn recording_capability_enables_video_and_an_explicit_countdown() {
        let (send, receive) = std::sync::mpsc::channel();
        let mut runtime = runtime(
            OverlayState::default()
                .with_recording_available()
                .with_intent_sender(send),
        );
        assert!(runtime.find("overlay-recording-countdown").is_none());
        click(&mut runtime, "overlay-media-video");
        assert_eq!(runtime.state.media, CaptureMode::Video);
        assert_eq!(
            receive.try_recv().unwrap(),
            UiIntent::Overlay(OverlayIntent::SetMedia(CaptureMode::Video))
        );
        for seconds in [3, 5, 0] {
            click(&mut runtime, "overlay-recording-countdown");
            assert_eq!(runtime.state.recording_countdown, seconds);
            assert_eq!(
                receive.try_recv().unwrap(),
                UiIntent::Overlay(OverlayIntent::SetRecordingCountdown(seconds))
            );
        }
        let bar = element_rect(&runtime, "overlay-command-bar");
        let close = element_rect(&runtime, "overlay-cancel");
        assert!(close[0] + close[2] <= bar[0] + bar[2]);
        runtime.key(KeyEvent::from(Key::Text("4".to_owned())));
        runtime.frame(0.0);
        assert_eq!(runtime.state.mode, OverlayMode::Region);
        assert!(receive.try_recv().is_err());
        click(&mut runtime, "overlay-mode-display");
        assert_eq!(
            receive.try_recv().unwrap(),
            UiIntent::Overlay(OverlayIntent::SetMode(OverlayMode::Display))
        );
        // Focused toolbar buttons handle Enter themselves. Global confirm applies in selection.
        runtime.update(|_, tx| tx.blur());
        runtime.frame(0.0);
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(0.0);
        assert!(matches!(
            receive.try_recv().unwrap(),
            UiIntent::Overlay(OverlayIntent::Confirm { .. })
        ));
    }

    #[test]
    fn selection_is_shared_between_display_states() {
        let displays = [
            OverlayDisplay::headless(0, 0.0),
            OverlayDisplay::headless(1, 800.0),
        ];
        let shared = shared_selection_for_displays(&displays);
        let first = OverlayState::new(displays[0].clone(), shared.clone());
        let second = OverlayState::new(displays[1].clone(), shared);
        let before = second.model().revision;
        let mut runtime = runtime(first);
        runtime.key(KeyEvent {
            key: Key::Right,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(second.model().revision > before);
    }

    #[test]
    fn keyboard_confirm_cancel_and_help_are_typed_and_accessible() {
        let state = OverlayState::default();
        state.model().selection_visible = true;
        let mut runtime = runtime(state);
        runtime.key(KeyEvent {
            key: Key::Text("?".to_owned()),
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(runtime.find("overlay-keyboard-help").is_some());
        assert_eq!(runtime.state.last_intent, Some(OverlayIntent::ShowHelp));
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(matches!(
            runtime.state.last_intent,
            Some(OverlayIntent::Confirm {
                window_id: None,
                ..
            })
        ));
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(runtime.state.last_intent, Some(OverlayIntent::Cancel));
    }

    #[test]
    fn dragging_dimmed_background_creates_a_new_region() {
        let mut runtime = runtime(OverlayState::default());
        runtime.pointer_down(50.0, 90.0);
        runtime.pointer_move(132.0, 194.0);
        runtime.pointer_up(132.0, 194.0);
        runtime.frame(0.0);
        let rect = runtime.state.model().selection.rect();
        assert_eq!(
            rect,
            DocumentRect::from_xywh(50.0, 90.0, 82.0, 104.0).unwrap()
        );
        assert!(matches!(
            runtime.state.last_intent,
            Some(OverlayIntent::Confirm {
                rect: confirmed,
                window_id: None,
            }) if confirmed == rect
        ));
    }

    #[test]
    fn a_video_region_waits_for_confirmation_and_its_dotted_edge_moves_it() {
        let mut state = OverlayState::default().with_recording_available();
        state.media = CaptureMode::Video;
        let mut runtime = runtime(state);
        runtime.pointer_down(100.0, 180.0);
        runtime.pointer_move(340.0, 360.0);
        runtime.pointer_up(340.0, 360.0);
        runtime.frame(0.0);
        assert_eq!(runtime.state.last_intent, None);
        assert!(runtime.find("overlay-recording-frame").is_some());
        let (x, y) = runtime.find("overlay-recording-edge-bottom").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_move(x + 50.0, y - 30.0);
        runtime.pointer_up(x + 50.0, y - 30.0);
        runtime.frame(0.0);
        assert_eq!(runtime.state.last_intent, None);
        let moved = DocumentRect::from_xywh(150.0, 150.0, 240.0, 180.0).unwrap();
        assert_eq!(runtime.state.model().selection.rect(), moved);
        click(&mut runtime, "overlay-start-recording");
        assert_eq!(
            runtime.state.last_intent,
            Some(OverlayIntent::Confirm {
                rect: moved,
                window_id: None
            })
        );
    }

    #[test]
    fn moving_a_video_region_clamps_its_size_on_the_selected_display() {
        let left = OverlayDisplay::headless(0, -800.0);
        let right = OverlayDisplay::headless(1, 0.0);
        let shared = shared_selection_for_displays(&[left.clone(), right]);
        let mut state = OverlayState::new(left.clone(), shared).with_recording_available();
        state.media = CaptureMode::Video;
        let rect = DocumentRect::from_xywh(-320.0, 90.0, 240.0, 180.0).unwrap();
        let bounds = state.model().selection.bounds();
        let minimum = state.model().selection.minimum_size();
        state.model().selection = Selection::new(rect, bounds, minimum).unwrap();
        let mut local = state.bounded_region(state.model().selection);
        assert!(local.move_by(Vector::new(1000.0, 0.0).unwrap()));
        assert_eq!(local.rect().right(), left.bounds().right());
        assert_eq!(local.rect().size(), rect.size());
        assert_eq!(state.model().selection.bounds(), bounds);
    }

    #[test]
    fn recording_frame_tiles_have_two_red_pixels_followed_by_a_gap() {
        let dots = recording_dot_tile(6, 2, true).rgba();
        let vertical = recording_dot_tile(2, 6, false).rgba();
        for (row, column) in (0..2).flat_map(|row| (0..6).map(move |column| (row, column))) {
            let expected = if column < 2 { RECORDING_RED } else { [0; 4] };
            let horizontal_offset = (row * 6 + column) * 4;
            let vertical_offset = (column * 2 + row) * 4;
            assert_eq!(dots[horizontal_offset..horizontal_offset + 4], expected);
            assert_eq!(vertical[vertical_offset..vertical_offset + 4], expected);
        }
    }

    #[test]
    fn window_mode_uses_frozen_window_rectangles() {
        let window_rect = DocumentRect::from_xywh(40.0, 86.0, 260.0, 180.0).unwrap();
        let state = OverlayState::default().with_frozen_windows(vec![FrozenWindowMetadata::new(
            17,
            "Project window",
            window_rect,
        )]);
        let mut runtime = runtime(state);
        click(&mut runtime, "overlay-mode-window");
        assert!(runtime.find("window-candidate-17").is_some());
        let (x, y) = runtime.find("window-candidate-17").unwrap();
        runtime.pointer_move(x, y);
        runtime.frame(0.0);
        assert_eq!(runtime.state.hovered_window, Some(17));
        click(&mut runtime, "window-candidate-17");
        assert_eq!(runtime.state.model().selection.rect(), window_rect);
        assert_eq!(runtime.state.model().selected_window, Some(17));
        assert_eq!(
            runtime.state.last_intent,
            Some(OverlayIntent::Confirm {
                rect: window_rect,
                window_id: Some(17),
            })
        );
        assert!(runtime.a11y_json().contains("Select window Project window"));
    }

    #[test]
    fn overlapping_window_confirmation_preserves_the_exact_selected_identity() {
        let first = DocumentRect::from_xywh(40.0, 80.0, 300.0, 220.0).unwrap();
        let second = DocumentRect::from_xywh(80.0, 100.0, 300.0, 220.0).unwrap();
        let state = OverlayState::default().with_frozen_windows(vec![
            FrozenWindowMetadata::new(41, "First", first),
            FrozenWindowMetadata::new(42, "Second", second),
        ]);
        let mut runtime = runtime(state);
        click(&mut runtime, "overlay-mode-window");
        runtime.state.select_window_by_id(41);
        runtime.state.confirm();
        assert_eq!(
            runtime.state.last_intent,
            Some(OverlayIntent::Confirm {
                rect: first,
                window_id: Some(41),
            })
        );
    }

    #[test]
    fn shared_selection_notifies_every_registered_overlay() {
        let display = OverlayDisplay::headless(0, 0.0);
        let shared = shared_selection_for_displays(std::slice::from_ref(&display));
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .wakers
            .insert(
                99,
                Arc::new(move || {
                    count.fetch_add(1, Ordering::Relaxed);
                }),
            );
        let mut runtime = runtime(OverlayState::new(display, shared));
        runtime.key(KeyEvent {
            key: Key::Right,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.0);
        assert!(wakes.load(Ordering::Relaxed) > 0);
    }
}
