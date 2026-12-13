//! A short-lived desktop notification for a completed capture.

use std::sync::mpsc::Sender;

use rune::tok::type_;
use rune::{
    Align, ConfiguredOverlay, Cursor, Cx, El, KeyPolicy, OverlayInput, OverlayLevel,
    OverlayOptions, OverlayPlacement, OverlaySpec, Pixels, ScreenEdge, SurfaceFit, col, el, row,
    text,
};
use runeshot_domain::{DocumentId, RecordingSessionId};

use crate::icons::{Icon, icon};
use crate::tokens::{ContrastMode, Tokens};
use crate::{ThemeMode, UiIntent};

const SIZE: (f32, f32) = (320.0, 222.0);
const MARGIN: f32 = 12.0;
const CLOSE_SIZE: f32 = 28.0;
const IMAGE_HEIGHT: f32 = 136.0;
pub const THUMBNAIL_SIZE: (u32, u32) = (576, 288);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewId {
    Screenshot(DocumentId),
    Recording(RecordingSessionId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewAction {
    Open,
    Dismiss,
}

#[derive(Debug)]
pub struct PreviewState {
    active: Option<Preview>,
    sender: Sender<UiIntent>,
    theme: ThemeMode,
}

#[derive(Debug)]
struct Preview {
    id: PreviewId,
    thumbnail: Option<Pixels>,
    status: String,
}

impl PreviewState {
    pub fn new(sender: Sender<UiIntent>, theme: ThemeMode) -> Self {
        Self {
            active: None,
            sender,
            theme,
        }
    }

    pub fn show(&mut self, id: PreviewId, thumbnail: Option<Pixels>, status: String) {
        self.active = Some(Preview {
            id,
            thumbnail,
            status,
        });
    }

    pub fn clear(&mut self) {
        self.active = None;
    }

    pub fn set_theme(&mut self, theme: ThemeMode) {
        self.theme = theme;
    }

    fn dispatch(&self, id: PreviewId, action: PreviewAction) {
        let _disconnected = self.sender.send(UiIntent::CapturePreview { id, action });
    }
}

fn view(state: &PreviewState, cx: &mut Cx<PreviewState>) -> El {
    let Some(preview) = &state.active else {
        return el();
    };
    let id = preview.id;
    let (title, glyph, open_label, dismiss_label, image_label) = match id {
        PreviewId::Screenshot(_) => (
            "Screenshot",
            Icon::Capture,
            "Open screenshot in ReClip",
            "Dismiss screenshot preview",
            "Screenshot thumbnail",
        ),
        PreviewId::Recording(_) => (
            "Recording",
            Icon::Video,
            "Open recording in ReClip",
            "Dismiss recording preview",
            "First frame of recording",
        ),
    };
    let tokens = Tokens::resolve_system(
        state.theme.resolve(cx.system_dark()),
        ContrastMode::Normal,
        cx.system_contrast(),
    );
    let thumbnail = el()
        .w_full()
        .h(IMAGE_HEIGHT)
        .min_h(0.0)
        .radius(5.0)
        .fill(tokens.canvas_gutter);
    let thumbnail = if let Some(pixels) = &preview.thumbnail {
        thumbnail
            .role("img")
            .label(image_label)
            .pixels_fit(pixels, SurfaceFit::Fit)
    } else {
        thumbnail.center().child(
            text("First frame unavailable")
                .font(type_::LABEL)
                .color(tokens.text_secondary),
        )
    };
    let open = col()
        .key("open-capture-preview")
        .role("button")
        .label(open_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h_full()
        .padding(MARGIN)
        .gap(8.0)
        .radius(10.0)
        .fill(tokens.bar_bg)
        .border(1.0, tokens.border_strong)
        .hover(tokens.surface_2)
        .press(tokens.surface_3)
        .focus_ring(2.0, -3.0, tokens.focus)
        .on_press_tx(move |state: &mut PreviewState, _| state.dispatch(id, PreviewAction::Open))
        .child(
            row()
                .h(CLOSE_SIZE)
                .center_y()
                .gap(8.0)
                .child(icon(glyph, tokens.text_primary).size(16.0, 16.0))
                .child(text(title).font(type_::LABEL).color(tokens.text_primary)),
        )
        .child(thumbnail)
        .child(
            row()
                .center_y()
                .gap(8.0)
                .child(
                    text(&preview.status)
                        .font(type_::LABEL)
                        .color(tokens.text_secondary)
                        .grow(1.0),
                )
                .child(text("Edit").font(type_::LABEL).color(tokens.link)),
        );

    let dismiss = row()
        .key("dismiss-capture-preview")
        .absolute(SIZE.0 - MARGIN - CLOSE_SIZE, MARGIN)
        .role("button")
        .label(dismiss_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(CLOSE_SIZE, CLOSE_SIZE)
        .center()
        .radius(6.0)
        .hover(tokens.surface_3)
        .focus_ring(2.0, 1.0, tokens.focus)
        .on_press_tx(move |state: &mut PreviewState, _| state.dispatch(id, PreviewAction::Dismiss))
        .child(icon(Icon::Cancel, tokens.text_primary).size(16.0, 16.0));

    el().w_full().h_full().child(open).child(dismiss)
}

pub fn configured_preview() -> ConfiguredOverlay<PreviewState> {
    let mut spec = OverlaySpec::new("ReClip capture preview", SIZE, view);
    spec.interactive = true;
    spec.options(OverlayOptions {
        placement: Some(OverlayPlacement::Edge {
            edge: ScreenEdge::Bottom,
            margin: 16.0,
            align: Align::End,
            inset: 16.0,
        }),
        level: OverlayLevel::AboveStatus,
        keys: KeyPolicy::None,
        input: OverlayInput::All,
        exclude_from_capture: true,
        ..OverlayOptions::default()
    })
    .release_gpu_when_hidden()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use rune::{Env, Runtime};

    use super::*;

    #[test]
    fn preview_open_and_dismiss_route_to_the_visible_capture() {
        let (sender, receiver) = channel();
        let mut runtime = Runtime::new(
            PreviewState::new(sender, ThemeMode::Dark),
            view,
            SIZE,
            Env::new(true, 1.0),
        );
        let screenshot = PreviewId::Screenshot(DocumentId::new());
        let recording = PreviewId::Recording(RecordingSessionId::new());
        for (id, key, action) in [
            (
                screenshot,
                "dismiss-capture-preview",
                PreviewAction::Dismiss,
            ),
            (screenshot, "open-capture-preview", PreviewAction::Open),
            (recording, "dismiss-capture-preview", PreviewAction::Dismiss),
            (recording, "open-capture-preview", PreviewAction::Open),
        ] {
            runtime.update(|state, _| {
                state.show(id, Some(Pixels::new()), "Copied to clipboard".to_owned())
            });
            runtime.frame(0.0);
            let (x, y) = runtime.find(key).expect("preview button is visible");
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.0);
            assert_eq!(
                receiver
                    .try_recv()
                    .unwrap_or_else(|error| panic!("{key}: {error}")),
                UiIntent::CapturePreview { id, action }
            );
            assert!(receiver.try_recv().is_err());
        }
    }
}
