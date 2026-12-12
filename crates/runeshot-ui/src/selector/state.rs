//! Platform-neutral selector interaction state.
//!
//! [`SelectorPhysicalPoint`] and [`SelectorPhysicalRect`] are exact integer physical pixels in
//! the Windows virtual desktop. Rune converts them to monitor-local DIPs only at the view edge.
//! Checked domain adapters reject fractional native bounds instead of silently rounding them.

use std::collections::VecDeque;

use crate::{CaptureMode, ThemeMode};
use rune::{Key, KeyEvent};
use runeshot_domain::CaptureSessionId;

/// Maximum undrained selector actions. Replaceable actions are coalesced before this limit.
pub const MAX_PENDING_SELECTOR_INTENTS: usize = 8;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TargetMode {
    #[default]
    Region,
    Window,
    Display,
    FullDesktop,
}

impl TargetMode {
    pub const ALL: [Self; 4] = [Self::Region, Self::Window, Self::Display, Self::FullDesktop];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Region => "Region",
            Self::Window => "Window",
            Self::Display => "Display",
            Self::FullDesktop => "Full desktop",
        }
    }
    pub const fn shortcut(self) -> &'static str {
        match self {
            Self::Region => "1",
            Self::Window => "2",
            Self::Display => "3",
            Self::FullDesktop => "4",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RegionWorkflow {
    #[default]
    Quick,
    Adjustable,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SelectorPhysicalPoint {
    pub x: i32,
    pub y: i32,
}

impl SelectorPhysicalPoint {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectorPhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectorGeometryError {
    Fractional,
    OutOfRange,
    Empty,
}

impl SelectorPhysicalRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            None
        } else {
            Some(Self {
                x,
                y,
                width,
                height,
            })
        }
    }
    pub fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }
    pub fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }
    pub fn contains(self, point: SelectorPhysicalPoint) -> bool {
        i64::from(point.x) >= i64::from(self.x)
            && i64::from(point.y) >= i64::from(self.y)
            && i64::from(point.x) < self.right()
            && i64::from(point.y) < self.bottom()
    }
    pub fn intersection(self, other: Self) -> Option<Self> {
        Self::from_edges(
            i64::from(self.x).max(i64::from(other.x)),
            i64::from(self.y).max(i64::from(other.y)),
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        )
    }
    pub fn union(self, other: Self) -> Option<Self> {
        Self::from_edges(
            i64::from(self.x).min(i64::from(other.x)),
            i64::from(self.y).min(i64::from(other.y)),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }
    pub fn translated(self, dx: i32, dy: i32) -> Option<Self> {
        Self::new(
            self.x.checked_add(dx)?,
            self.y.checked_add(dy)?,
            self.width,
            self.height,
        )
    }
    pub fn try_from_domain(
        rect: runeshot_domain::DesktopRect,
    ) -> Result<Self, SelectorGeometryError> {
        let values = [
            rect.left(),
            rect.top(),
            rect.size().width(),
            rect.size().height(),
        ];
        if values.iter().any(|value| value.fract() != 0.0) {
            return Err(SelectorGeometryError::Fractional);
        }
        Self::new(
            exact_i32(values[0])?,
            exact_i32(values[1])?,
            exact_u32(values[2])?,
            exact_u32(values[3])?,
        )
        .ok_or(SelectorGeometryError::Empty)
    }
    pub fn to_domain(self) -> runeshot_domain::DesktopRect {
        runeshot_domain::DesktopRect::from_xywh(
            f64::from(self.x),
            f64::from(self.y),
            f64::from(self.width),
            f64::from(self.height),
        )
        .expect("integer selector geometry is valid domain geometry")
    }
    fn from_edges(left: i64, top: i64, right: i64, bottom: i64) -> Option<Self> {
        if right <= left || bottom <= top {
            return None;
        }
        Self::new(
            i32::try_from(left).ok()?,
            i32::try_from(top).ok()?,
            u32::try_from(right - left).ok()?,
            u32::try_from(bottom - top).ok()?,
        )
    }
}

fn exact_i32(value: f64) -> Result<i32, SelectorGeometryError> {
    if value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
        Err(SelectorGeometryError::OutOfRange)
    } else {
        #[allow(clippy::cast_possible_truncation)]
        {
            Ok(value as i32)
        }
    }
}
fn exact_u32(value: f64) -> Result<u32, SelectorGeometryError> {
    if value < 0.0 || value > f64::from(u32::MAX) {
        Err(SelectorGeometryError::OutOfRange)
    } else {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            Ok(value as u32)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorLayout {
    pub id: u64,
    pub label: String,
    pub bounds: SelectorPhysicalRect,
    pub work_area: SelectorPhysicalRect,
    pub scale: f64,
}
impl MonitorLayout {
    pub fn new(
        id: u64,
        label: impl Into<String>,
        bounds: SelectorPhysicalRect,
        work_area: SelectorPhysicalRect,
        scale: f64,
    ) -> Option<Self> {
        if !scale.is_finite() || scale <= 0.0 || bounds.intersection(work_area) != Some(work_area) {
            return None;
        }
        Some(Self {
            id,
            label: label.into(),
            bounds,
            work_area,
            scale,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectorCommit {
    Region(SelectorPhysicalRect),
    Window {
        window_id: u64,
        bounds: SelectorPhysicalRect,
    },
    Display {
        display_id: u64,
        bounds: SelectorPhysicalRect,
    },
    FullDesktop(SelectorPhysicalRect),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectorIntent {
    SetMedia {
        session_id: CaptureSessionId,
        media: CaptureMode,
    },
    SetTarget {
        session_id: CaptureSessionId,
        target: TargetMode,
    },
    OpenOptions {
        session_id: CaptureSessionId,
    },
    Commit {
        session_id: CaptureSessionId,
        media: CaptureMode,
        target: SelectorCommit,
    },
    Cancel {
        session_id: CaptureSessionId,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SelectorPhase {
    #[default]
    Inactive,
    Armed,
    DraggingRegion {
        anchor: SelectorPhysicalPoint,
        cursor: SelectorPhysicalPoint,
    },
    AdjustingRegion {
        selection: SelectorPhysicalRect,
    },
    HoveringWindow {
        window_id: Option<u64>,
        bounds: Option<SelectorPhysicalRect>,
    },
    HoveringDisplay {
        display_id: Option<u64>,
    },
    Committing,
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
struct ResizeGesture {
    origin: SelectorPhysicalRect,
    resize_left: bool,
    resize_top: bool,
}

#[derive(Clone, Debug)]
pub struct SelectorState {
    pub session_id: Option<CaptureSessionId>,
    pub phase: SelectorPhase,
    pub media: CaptureMode,
    pub target_mode: TargetMode,
    pub region_workflow: RegionWorkflow,
    pub theme: ThemeMode,
    pub system_dark: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub monitors: Vec<MonitorLayout>,
    pub active_monitor_id: Option<u64>,
    pub render_monitor_id: Option<u64>,
    pub pointer: SelectorPhysicalPoint,
    intents: VecDeque<SelectorIntent>,
    intent_high_water: usize,
    resize_gesture: Option<ResizeGesture>,
}

impl Default for SelectorState {
    fn default() -> Self {
        Self {
            session_id: None,
            phase: SelectorPhase::Inactive,
            media: CaptureMode::Image,
            target_mode: TargetMode::Region,
            region_workflow: RegionWorkflow::Quick,
            theme: ThemeMode::System,
            system_dark: true,
            high_contrast: false,
            reduced_motion: false,
            monitors: Vec::new(),
            active_monitor_id: None,
            render_monitor_id: None,
            pointer: SelectorPhysicalPoint::default(),
            intents: VecDeque::new(),
            intent_high_water: 0,
            resize_gesture: None,
        }
    }
}

impl SelectorState {
    pub fn begin(
        &mut self,
        session_id: CaptureSessionId,
        monitors: Vec<MonitorLayout>,
        pointer: SelectorPhysicalPoint,
    ) -> bool {
        if monitors.is_empty()
            || monitors
                .iter()
                .all(|monitor| !monitor.bounds.contains(pointer))
        {
            return false;
        }
        self.session_id = Some(session_id);
        self.phase = SelectorPhase::Armed;
        self.monitors = monitors;
        self.pointer = pointer;
        self.active_monitor_id = self.monitor_at(pointer).map(|monitor| monitor.id);
        self.render_monitor_id = self.active_monitor_id;
        self.resize_gesture = None;
        true
    }
    pub const fn is_active(&self) -> bool {
        !matches!(
            self.phase,
            SelectorPhase::Inactive | SelectorPhase::Cancelled
        )
    }
    pub fn active_monitor(&self) -> Option<&MonitorLayout> {
        let id = self.active_monitor_id?;
        self.monitors.iter().find(|m| m.id == id)
    }
    pub fn render_monitor(&self) -> Option<&MonitorLayout> {
        let id = self.render_monitor_id?;
        self.monitors.iter().find(|m| m.id == id)
    }
    pub fn monitor_at(&self, point: SelectorPhysicalPoint) -> Option<&MonitorLayout> {
        self.monitors.iter().find(|m| m.bounds.contains(point))
    }
    pub fn virtual_bounds(&self) -> Option<SelectorPhysicalRect> {
        let mut monitors = self.monitors.iter();
        let first = monitors.next()?.bounds;
        monitors.try_fold(first, |bounds, monitor| bounds.union(monitor.bounds))
    }
    pub fn selection(&self) -> Option<SelectorPhysicalRect> {
        match self.phase {
            SelectorPhase::DraggingRegion { anchor, cursor } => drag_rect(anchor, cursor),
            SelectorPhase::AdjustingRegion { selection } => Some(selection),
            _ => None,
        }
    }
    pub fn highlighted_target(&self) -> Option<SelectorPhysicalRect> {
        match self.phase {
            SelectorPhase::HoveringWindow { bounds, .. } => bounds,
            SelectorPhase::HoveringDisplay {
                display_id: Some(id),
            } => self.monitors.iter().find(|m| m.id == id).map(|m| m.bounds),
            SelectorPhase::Armed if self.target_mode == TargetMode::FullDesktop => {
                self.virtual_bounds()
            }
            _ => None,
        }
    }
    pub fn drain_intents(&mut self) -> Vec<SelectorIntent> {
        self.intents.drain(..).collect()
    }

    pub fn pending_intent_count(&self) -> usize {
        self.intents.len()
    }

    pub const fn intent_high_water(&self) -> usize {
        self.intent_high_water
    }
    pub fn set_media(&mut self, session_id: CaptureSessionId, media: CaptureMode) -> bool {
        if !self.accepts(session_id) || self.media == media {
            return false;
        }
        self.media = media;
        self.queue_replaceable(SelectorIntent::SetMedia { session_id, media });
        true
    }
    pub fn set_target_mode(&mut self, session_id: CaptureSessionId, target: TargetMode) -> bool {
        if !self.accepts(session_id) || self.target_mode == target {
            return false;
        }
        self.target_mode = target;
        self.phase = match target {
            TargetMode::Region | TargetMode::FullDesktop => SelectorPhase::Armed,
            TargetMode::Window => SelectorPhase::HoveringWindow {
                window_id: None,
                bounds: None,
            },
            TargetMode::Display => SelectorPhase::HoveringDisplay { display_id: None },
        };
        self.queue_replaceable(SelectorIntent::SetTarget { session_id, target });
        true
    }
    pub fn open_options(&mut self, session_id: CaptureSessionId) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        self.queue_replaceable(SelectorIntent::OpenOptions { session_id });
        true
    }
    pub fn pointer_moved(
        &mut self,
        session_id: CaptureSessionId,
        point: SelectorPhysicalPoint,
        monitor_dwell_complete: bool,
    ) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        self.pointer = point;
        if let SelectorPhase::DraggingRegion { anchor, .. } = self.phase {
            self.phase = SelectorPhase::DraggingRegion {
                anchor,
                cursor: point,
            };
            return true;
        }
        if monitor_dwell_complete && let Some(id) = self.monitor_at(point).map(|m| m.id) {
            self.active_monitor_id = Some(id);
        }
        true
    }
    pub fn pointer_down(
        &mut self,
        session_id: CaptureSessionId,
        point: SelectorPhysicalPoint,
    ) -> bool {
        if !self.accepts(session_id) || self.target_mode != TargetMode::Region {
            return false;
        }
        self.pointer = point;
        self.phase = SelectorPhase::DraggingRegion {
            anchor: point,
            cursor: point,
        };
        true
    }
    pub fn pointer_up(
        &mut self,
        session_id: CaptureSessionId,
        point: SelectorPhysicalPoint,
    ) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let SelectorPhase::DraggingRegion { anchor, .. } = self.phase else {
            return false;
        };
        let Some(selection) = drag_rect(anchor, point) else {
            self.phase = SelectorPhase::Armed;
            return false;
        };
        self.pointer = point;
        match self.region_workflow {
            RegionWorkflow::Quick => self.commit(session_id, SelectorCommit::Region(selection)),
            RegionWorkflow::Adjustable => {
                self.phase = SelectorPhase::AdjustingRegion { selection };
                true
            }
        }
    }
    /// Native host boundary: feed the window hit-test at the current pointer position.
    pub fn feed_native_window_hover(
        &mut self,
        session_id: CaptureSessionId,
        window_id: Option<u64>,
        bounds: Option<SelectorPhysicalRect>,
    ) -> bool {
        if !self.accepts(session_id) || self.target_mode != TargetMode::Window {
            return false;
        }
        self.phase = SelectorPhase::HoveringWindow { window_id, bounds };
        true
    }
    /// Native host boundary: feed the display hit-test at the current pointer position.
    pub fn feed_native_display_hover(
        &mut self,
        session_id: CaptureSessionId,
        display_id: Option<u64>,
    ) -> bool {
        if !self.accepts(session_id) || self.target_mode != TargetMode::Display {
            return false;
        }
        self.phase = SelectorPhase::HoveringDisplay { display_id };
        true
    }
    pub fn click_target(&mut self, session_id: CaptureSessionId) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let target = match self.phase {
            SelectorPhase::HoveringWindow {
                window_id: Some(window_id),
                bounds: Some(bounds),
            } => SelectorCommit::Window { window_id, bounds },
            SelectorPhase::HoveringDisplay {
                display_id: Some(display_id),
            } => {
                let Some(bounds) = self
                    .monitors
                    .iter()
                    .find(|m| m.id == display_id)
                    .map(|m| m.bounds)
                else {
                    return false;
                };
                SelectorCommit::Display { display_id, bounds }
            }
            SelectorPhase::Armed if self.target_mode == TargetMode::FullDesktop => {
                let Some(bounds) = self.virtual_bounds() else {
                    return false;
                };
                SelectorCommit::FullDesktop(bounds)
            }
            _ => return false,
        };
        self.commit(session_id, target)
    }
    pub fn confirm(&mut self, session_id: CaptureSessionId) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        match self.phase {
            SelectorPhase::AdjustingRegion { selection } => {
                self.commit(session_id, SelectorCommit::Region(selection))
            }
            _ => self.click_target(session_id),
        }
    }
    pub fn move_selection(&mut self, session_id: CaptureSessionId, dx: i32, dy: i32) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let SelectorPhase::AdjustingRegion { selection } = self.phase else {
            return false;
        };
        let Some(bounds) = self.virtual_bounds() else {
            return false;
        };
        let Some(mut next) = selection.translated(dx, dy) else {
            return false;
        };
        next.x = i32::try_from(
            i64::from(next.x).clamp(i64::from(bounds.x), bounds.right() - i64::from(next.width)),
        )
        .unwrap_or(bounds.x);
        next.y = i32::try_from(i64::from(next.y).clamp(
            i64::from(bounds.y),
            bounds.bottom() - i64::from(next.height),
        ))
        .unwrap_or(bounds.y);
        self.phase = SelectorPhase::AdjustingRegion { selection: next };
        true
    }
    pub fn begin_resize_gesture(
        &mut self,
        session_id: CaptureSessionId,
        resize_left: bool,
        resize_top: bool,
    ) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let SelectorPhase::AdjustingRegion { selection } = self.phase else {
            return false;
        };
        self.resize_gesture = Some(ResizeGesture {
            origin: selection,
            resize_left,
            resize_top,
        });
        true
    }
    /// Applies Rune's total drag delta to the stored gesture origin, never to the last Move.
    pub fn update_resize_gesture(
        &mut self,
        session_id: CaptureSessionId,
        dx: i32,
        dy: i32,
    ) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let Some(g) = self.resize_gesture else {
            return false;
        };
        self.resize_from(session_id, g.origin, g.resize_left, g.resize_top, dx, dy)
    }
    pub fn finish_resize_gesture(&mut self, session_id: CaptureSessionId, cancelled: bool) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let Some(g) = self.resize_gesture.take() else {
            return false;
        };
        if cancelled {
            self.phase = SelectorPhase::AdjustingRegion {
                selection: g.origin,
            };
        }
        true
    }
    pub fn resize_selection(
        &mut self,
        session_id: CaptureSessionId,
        resize_left: bool,
        resize_top: bool,
        dx: i32,
        dy: i32,
    ) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let SelectorPhase::AdjustingRegion { selection } = self.phase else {
            return false;
        };
        self.resize_from(session_id, selection, resize_left, resize_top, dx, dy)
    }
    fn resize_from(
        &mut self,
        session_id: CaptureSessionId,
        origin: SelectorPhysicalRect,
        resize_left: bool,
        resize_top: bool,
        dx: i32,
        dy: i32,
    ) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        let Some(bounds) = self.virtual_bounds() else {
            return false;
        };
        let (mut left, mut top, mut right, mut bottom) = (
            i64::from(origin.x),
            i64::from(origin.y),
            origin.right(),
            origin.bottom(),
        );
        if resize_left {
            left = (left + i64::from(dx)).clamp(i64::from(bounds.x), right - 1);
        } else {
            right = (right + i64::from(dx)).clamp(left + 1, bounds.right());
        }
        if resize_top {
            top = (top + i64::from(dy)).clamp(i64::from(bounds.y), bottom - 1);
        } else {
            bottom = (bottom + i64::from(dy)).clamp(top + 1, bounds.bottom());
        }
        let Some(next) = SelectorPhysicalRect::from_edges(left, top, right, bottom) else {
            return false;
        };
        self.phase = SelectorPhase::AdjustingRegion { selection: next };
        true
    }
    pub fn cancel(&mut self, session_id: CaptureSessionId) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        self.phase = SelectorPhase::Cancelled;
        self.resize_gesture = None;
        self.queue_terminal(SelectorIntent::Cancel { session_id });
        true
    }
    pub fn key(&mut self, session_id: CaptureSessionId, event: &KeyEvent) -> bool {
        if !self.accepts(session_id) {
            return false;
        }
        match &event.key {
            Key::Escape => self.cancel(session_id),
            Key::Enter => self.confirm(session_id),
            Key::Text(v) if v == "1" => self.set_target_mode(session_id, TargetMode::Region),
            Key::Text(v) if v == "2" => self.set_target_mode(session_id, TargetMode::Window),
            Key::Text(v) if v == "3" => self.set_target_mode(session_id, TargetMode::Display),
            Key::Text(v) if v == "4" => self.set_target_mode(session_id, TargetMode::FullDesktop),
            Key::Text(v) if v.eq_ignore_ascii_case("i") => {
                self.set_media(session_id, CaptureMode::Image)
            }
            Key::Text(v) if v.eq_ignore_ascii_case("v") => {
                self.set_media(session_id, CaptureMode::Video)
            }
            Key::Left | Key::Right | Key::Up | Key::Down => self.nudge_adjustable(event),
            _ => false,
        }
    }
    fn nudge_adjustable(&mut self, event: &KeyEvent) -> bool {
        if !matches!(self.phase, SelectorPhase::AdjustingRegion { .. }) {
            return false;
        }
        let n = if event.mods.shift { 10 } else { 1 };
        let (dx, dy) = match event.key {
            Key::Left => (-n, 0),
            Key::Right => (n, 0),
            Key::Up => (0, -n),
            Key::Down => (0, n),
            _ => return false,
        };
        let session = self.session_id.expect("adjusting has a session");
        if event.mods.alt {
            self.resize_selection(session, false, false, dx, dy)
        } else {
            self.move_selection(session, dx, dy)
        }
    }
    fn commit(&mut self, session_id: CaptureSessionId, target: SelectorCommit) -> bool {
        self.phase = SelectorPhase::Committing;
        self.resize_gesture = None;
        self.queue_terminal(SelectorIntent::Commit {
            session_id,
            media: self.media,
            target,
        });
        true
    }
    fn accepts(&self, session_id: CaptureSessionId) -> bool {
        self.session_id == Some(session_id)
            && !matches!(
                self.phase,
                SelectorPhase::Inactive | SelectorPhase::Cancelled | SelectorPhase::Committing
            )
    }

    fn queue_replaceable(&mut self, intent: SelectorIntent) {
        let session_id = intent.session_id();
        self.intents
            .retain(|queued| !queued.same_replaceable_kind(session_id, intent));
        if self.intents.len() == MAX_PENDING_SELECTOR_INTENTS {
            let Some(index) = self.intents.iter().position(SelectorIntent::is_replaceable) else {
                return;
            };
            self.intents.remove(index);
        }
        self.intents.push_back(intent);
        self.note_intent_high_water();
    }

    fn queue_terminal(&mut self, intent: SelectorIntent) {
        let session_id = intent.session_id();
        self.intents
            .retain(|queued| !(queued.session_id() == session_id && queued.is_replaceable()));
        if self.intents.len() == MAX_PENDING_SELECTOR_INTENTS {
            if let Some(index) = self.intents.iter().position(SelectorIntent::is_replaceable) {
                self.intents.remove(index);
            } else {
                // A hard bound requires evicting the oldest completed session when callers fail
                // to drain across more than the capacity. The newly completed session is always
                // retained, and replaceable actions can never evict any terminal action.
                self.intents.pop_front();
            }
        }
        self.intents.push_back(intent);
        self.note_intent_high_water();
    }

    fn note_intent_high_water(&mut self) {
        self.intent_high_water = self.intent_high_water.max(self.intents.len());
    }
}

impl SelectorIntent {
    const fn session_id(self) -> CaptureSessionId {
        match self {
            Self::SetMedia { session_id, .. }
            | Self::SetTarget { session_id, .. }
            | Self::OpenOptions { session_id }
            | Self::Commit { session_id, .. }
            | Self::Cancel { session_id } => session_id,
        }
    }

    const fn is_replaceable(&self) -> bool {
        matches!(
            self,
            Self::SetMedia { .. } | Self::SetTarget { .. } | Self::OpenOptions { .. }
        )
    }

    fn same_replaceable_kind(self, session_id: CaptureSessionId, other: Self) -> bool {
        if self.session_id() != session_id {
            return false;
        }
        matches!(
            (self, other),
            (Self::SetMedia { .. }, Self::SetMedia { .. })
                | (Self::SetTarget { .. }, Self::SetTarget { .. })
                | (Self::OpenOptions { .. }, Self::OpenOptions { .. })
        )
    }
}

fn drag_rect(a: SelectorPhysicalPoint, b: SelectorPhysicalPoint) -> Option<SelectorPhysicalRect> {
    SelectorPhysicalRect::from_edges(
        i64::from(a.x).min(i64::from(b.x)),
        i64::from(a.y).min(i64::from(b.y)),
        i64::from(a.x).max(i64::from(b.x)),
        i64::from(a.y).max(i64::from(b.y)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(x: i32, y: i32, w: u32, h: u32) -> SelectorPhysicalRect {
        SelectorPhysicalRect::new(x, y, w, h).unwrap()
    }
    fn active(workflow: RegionWorkflow) -> (SelectorState, CaptureSessionId) {
        let mut state = SelectorState {
            region_workflow: workflow,
            ..SelectorState::default()
        };
        let id = CaptureSessionId::new();
        let monitors = vec![
            MonitorLayout::new(
                1,
                "Left",
                rect(-1200, 0, 1200, 1920),
                rect(-1200, 0, 1200, 1920),
                1.5,
            )
            .unwrap(),
            MonitorLayout::new(
                2,
                "Primary",
                rect(0, 0, 1920, 1080),
                rect(0, 0, 1920, 1040),
                1.0,
            )
            .unwrap(),
        ];
        assert!(state.begin(id, monitors, SelectorPhysicalPoint::new(100, 100)));
        (state, id)
    }
    #[test]
    fn domain_geometry_is_exact() {
        let r = rect(-20, 4, 300, 200);
        assert_eq!(SelectorPhysicalRect::try_from_domain(r.to_domain()), Ok(r));
        let f = runeshot_domain::DesktopRect::from_xywh(0.5, 0.0, 10.0, 10.0).unwrap();
        assert_eq!(
            SelectorPhysicalRect::try_from_domain(f),
            Err(SelectorGeometryError::Fractional)
        );
    }
    #[test]
    fn actions_queue_in_order() {
        let (mut s, id) = active(RegionWorkflow::Quick);
        s.set_media(id, CaptureMode::Video);
        s.set_target_mode(id, TargetMode::Window);
        assert_eq!(
            s.drain_intents(),
            vec![
                SelectorIntent::SetMedia {
                    session_id: id,
                    media: CaptureMode::Video
                },
                SelectorIntent::SetTarget {
                    session_id: id,
                    target: TargetMode::Window
                }
            ]
        );
    }
    #[test]
    fn stale_session_is_ignored() {
        let (mut s, id) = active(RegionWorkflow::Quick);
        let stale = CaptureSessionId::new();
        assert!(!s.set_media(stale, CaptureMode::Video));
        assert!(!s.cancel(stale));
        assert_eq!(s.drain_intents(), Vec::<SelectorIntent>::new());
        assert_eq!(s.session_id, Some(id));
    }
    #[test]
    fn resize_uses_total_delta() {
        let (mut s, id) = active(RegionWorkflow::Adjustable);
        s.pointer_down(id, SelectorPhysicalPoint::new(10, 20));
        s.pointer_up(id, SelectorPhysicalPoint::new(110, 220));
        s.begin_resize_gesture(id, false, false);
        s.update_resize_gesture(id, 10, 5);
        s.update_resize_gesture(id, 20, 15);
        assert_eq!(s.selection(), Some(rect(10, 20, 120, 215)));
        s.finish_resize_gesture(id, false);
    }
    #[test]
    fn native_hover_feed_and_click() {
        let (mut s, id) = active(RegionWorkflow::Quick);
        s.set_target_mode(id, TargetMode::Window);
        assert!(s.feed_native_window_hover(id, Some(99), Some(rect(20, 30, 400, 300))));
        assert_eq!(s.highlighted_target(), Some(rect(20, 30, 400, 300)));
        assert!(s.click_target(id));
        assert!(matches!(
            s.drain_intents().last(),
            Some(SelectorIntent::Commit {
                target: SelectorCommit::Window { window_id: 99, .. },
                ..
            })
        ));
    }
    #[test]
    fn full_desktop_highlight_and_commit() {
        let (mut s, id) = active(RegionWorkflow::Quick);
        s.set_target_mode(id, TargetMode::FullDesktop);
        assert_eq!(s.highlighted_target(), Some(rect(-1200, 0, 3120, 1920)));
        assert!(s.click_target(id));
    }

    #[test]
    fn toggle_flood_coalesces_and_commit_replaces_superseded_actions() {
        let (mut s, id) = active(RegionWorkflow::Quick);
        for index in 0..100 {
            let media = if index % 2 == 0 {
                CaptureMode::Image
            } else {
                CaptureMode::Video
            };
            let target = if index % 2 == 0 {
                TargetMode::Region
            } else {
                TargetMode::Window
            };
            s.set_media(id, media);
            s.set_target_mode(id, target);
            s.open_options(id);
            assert!(s.pending_intent_count() <= 3);
        }
        s.set_target_mode(id, TargetMode::Region);
        s.pointer_down(id, SelectorPhysicalPoint::new(10, 20));
        assert!(s.pointer_up(id, SelectorPhysicalPoint::new(110, 220)));
        let queued = s.drain_intents();
        assert_eq!(queued.len(), 1);
        assert!(matches!(
            queued[0],
            SelectorIntent::Commit {
                session_id,
                media: CaptureMode::Video,
                target: SelectorCommit::Region(_)
            } if session_id == id
        ));
        assert!(s.intent_high_water() <= MAX_PENDING_SELECTOR_INTENTS);
    }

    #[test]
    fn terminal_flood_is_bounded_and_retains_newest_cancel() {
        let (mut s, _) = active(RegionWorkflow::Quick);
        let monitors = s.monitors.clone();
        let mut newest = CaptureSessionId::new();
        for _ in 0..(MAX_PENDING_SELECTOR_INTENTS * 3) {
            newest = CaptureSessionId::new();
            assert!(s.begin(
                newest,
                monitors.clone(),
                SelectorPhysicalPoint::new(100, 100)
            ));
            s.open_options(newest);
            assert!(s.cancel(newest));
            assert!(s.pending_intent_count() <= MAX_PENDING_SELECTOR_INTENTS);
        }
        let queued = s.drain_intents();
        assert_eq!(queued.len(), MAX_PENDING_SELECTOR_INTENTS);
        assert!(matches!(
            queued.last(),
            Some(SelectorIntent::Cancel { session_id }) if *session_id == newest
        ));
        assert_eq!(s.intent_high_water(), MAX_PENDING_SELECTOR_INTENTS);
    }
}
