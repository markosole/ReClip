//! Pixel handles are immutable once a gesture has committed. History can restore
//! the exact base and overlays by sharing those handles, without copying a frame.
use super::{InkState, TILE, TileKey, Tiles};
use crate::State;
use rune::Pixels;
use runeshot_app::{DocumentOperationToken, DocumentRuntime};
use runeshot_domain::DocumentRect;
use runeshot_editor::HistoryRevision;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

const HISTORY_FRAMES: usize = 32;
const HISTORY_BYTES: u64 = 32 * 1024 * 1024;
// Beyond this size consolidate the display into a single GPU image off-thread.
const CONSOLIDATE_AFTER_TILES: usize = 32;

#[derive(Debug)]
struct Frame {
    revision: HistoryRevision,
    base_revision: HistoryRevision,
    base: Pixels,
    crop: Option<DocumentRect>,
    tiles: Tiles,
}

#[derive(Debug, Default)]
pub(super) struct PreviewCache {
    pub(super) current: Option<HistoryRevision>,
    pub(super) base_revision: Option<HistoryRevision>,
    history: VecDeque<Frame>,
    last_ink: Option<(HistoryRevision, HistoryRevision, Vec<TileKey>)>,
}

impl PreviewCache {
    pub(super) fn record_ink(
        &mut self,
        before: HistoryRevision,
        after: Option<HistoryRevision>,
        tiles: &Tiles,
    ) {
        self.last_ink = after
            .filter(|_| tiles.len() <= CONSOLIDATE_AFTER_TILES)
            .map(|after| (before, after, tiles.keys().copied().collect()));
    }
}

fn full_source(runtime: &DocumentRuntime) -> bool {
    let doc = runtime.editor().document();
    let source = runtime.background().surface();
    doc.quarter_turns() == 0
        && runtime.canvas_bounds() == doc.crop()
        && DocumentRect::from_xywh(
            0.,
            0.,
            f64::from(source.width()),
            f64::from(source.height()),
        )
        .is_ok_and(|rect| rect == doc.crop())
}

impl State {
    pub(super) fn preview_matches_revision(&self) -> bool {
        self.document_runtime().is_some_and(|r| {
            self.captured_pixels.is_some()
                && Some(r.editor().revision()) == self.ink.committed.current
        })
    }

    /// True when the editor can present this exact committed generation without a broker render.
    pub fn has_current_document_preview(&self, token: DocumentOperationToken) -> bool {
        self.document_runtime().is_some_and(|r| r.accepts(token))
            && self.preview_matches_revision()
            && self.ink.pending.len() <= CONSOLIDATE_AFTER_TILES
    }

    pub(crate) fn reset_capture_preview(&mut self) {
        self.committed_transform_preview = None;
        self.ink = InkState {
            broker_previews: self.ink.broker_previews,
            ..InkState::default()
        };
        if let (Some(rt), Some(base)) = (self.document_runtime(), self.captured_pixels.as_ref()) {
            let doc = rt.editor().document();
            let source = rt.background().surface();
            if rt.editor().revision() == HistoryRevision::default()
                && doc.nodes().is_empty()
                && full_source(rt)
                && base.size() == (source.width(), source.height())
            {
                let revision = rt.editor().revision();
                self.ink.committed.current = Some(revision);
                self.ink.committed.base_revision = Some(revision);
            }
        }
    }

    pub(crate) fn remember_committed_preview(&mut self) {
        if !self.preview_matches_revision() {
            return;
        }
        let revision = self.ink.committed.current.expect("verified revision");
        let history = &mut self.ink.committed.history;
        if history.iter().any(|frame| frame.revision == revision)
            || self.ink.pending.len() as u64 * tile_bytes() > HISTORY_BYTES
        {
            return;
        }
        history.push_back(Frame {
            revision,
            base_revision: self
                .ink
                .committed
                .base_revision
                .expect("verified base revision"),
            base: self
                .captured_pixels
                .as_ref()
                .expect("verified base")
                .clone(),
            crop: self.ink.published_crop,
            tiles: self.ink.pending.clone(),
        });
        self.trim_committed_previews();
    }

    pub(super) fn trim_committed_previews(&mut self) {
        let Some(base) = &self.captured_pixels else {
            return;
        };
        let history = &mut self.ink.committed.history;
        let mut bases = HashSet::from([Arc::as_ptr(&base.source)]);
        let mut bytes = 0u64;
        let keep = history
            .iter()
            .rev()
            .take(HISTORY_FRAMES)
            .take_while(|frame| {
                // Exclude the visible base; the UI owns it regardless of history. Count each
                // other full image once, and conservatively charge every saved tile handle.
                if bases.insert(Arc::as_ptr(&frame.base.source)) {
                    let (w, h) = frame.base.size();
                    bytes += u64::from(w) * u64::from(h) * 4;
                }
                bytes += frame.tiles.len() as u64 * tile_bytes();
                bytes <= HISTORY_BYTES
            })
            .count();
        history.drain(..history.len() - keep);
    }

    /// Keep the last warm Undo on the newly consolidated full image. Only its touched tiles
    /// need the previous pixels; outside those tiles the two revisions agree byte for byte.
    pub(super) fn preserve_predecessor(&mut self, next_base: &Pixels) {
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        let Some((before, after, keys)) = self.ink.committed.last_ink.as_ref() else {
            return;
        };
        if self.ink.pending.len() <= CONSOLIDATE_AFTER_TILES
            || self.ink.committed.current != Some(*after)
            || runtime.editor().revision() != *after
            || !full_source(runtime)
        {
            return;
        }
        let crop = runtime.editor().document().crop();
        let source = runtime.background().surface();
        let dimensions = (source.width(), source.height());
        let Some(base) = self.captured_pixels.as_ref() else {
            return;
        };
        let Some(index) = self
            .ink
            .committed
            .history
            .iter()
            .position(|f| f.revision == *before)
        else {
            return;
        };
        let old = &self.ink.committed.history[index];
        if next_base.size() != dimensions
            || base.size() != dimensions
            || !Arc::ptr_eq(&old.base.source, &base.source)
            || old.crop != self.ink.published_crop
        {
            return;
        }
        let Some(tiles) = base.with_rgba(|w, h, rgba| {
            keys.iter()
                .map(|&key| {
                    let tile = old.tiles.get(&key).cloned().unwrap_or_else(|| {
                        let (x, y) = (key.0 * TILE, key.1 * TILE);
                        let (tw, th) = ((w - x).min(TILE), (h - y).min(TILE));
                        let row = tw as usize * 4;
                        let mut bytes = Vec::with_capacity(row * th as usize);
                        for line in y..y + th {
                            let start = (line as usize * w as usize + x as usize) * 4;
                            bytes.extend_from_slice(&rgba[start..start + row]);
                        }
                        let tile = Pixels::new();
                        tile.set(tw, th, bytes);
                        tile
                    });
                    (key, tile)
                })
                .collect::<Tiles>()
        }) else {
            return;
        };
        let history = &mut self.ink.committed.history;
        let mut frame = history.remove(index).expect("located predecessor");
        frame.base = next_base.clone();
        frame.base_revision = *after;
        frame.crop = Some(crop);
        frame.tiles = tiles;
        history.push_back(frame);
    }

    pub(crate) fn restore_committed_preview(&mut self) {
        let Some(revision) = self.document_runtime().map(|r| r.editor().revision()) else {
            return;
        };
        if self.ink.committed.current == Some(revision) {
            return;
        }
        if self.ink.committed.base_revision == Some(revision) {
            self.ink.pending.clear();
            self.ink.committed.current = Some(revision);
            return;
        }
        if let Some(i) = self
            .ink
            .committed
            .history
            .iter()
            .position(|f| f.revision == revision)
        {
            let frame = self.ink.committed.history.remove(i).expect("located frame");
            self.captured_pixels = Some(frame.base);
            self.ink.published_crop = frame.crop;
            self.ink.pending = frame.tiles;
            self.ink.committed.current = Some(revision);
            self.ink.committed.base_revision = Some(frame.base_revision);
            self.trim_committed_previews();
        }
    }
}

const fn tile_bytes() -> u64 {
    TILE as u64 * TILE as u64 * 4
}

#[cfg(test)]
mod tests {
    use super::{CONSOLIDATE_AFTER_TILES, TILE};
    use crate::{EditorTool, State};
    use rune::{Phase, Pixels};
    use runeshot_app::DocumentRuntime;
    use runeshot_domain::{DipRect, DocumentId, DocumentPoint};
    use runeshot_export::{PixelFormat, PixelSurface, Rgba8, flatten_document};

    fn publishable(state: &State) -> Pixels {
        let rt = state.document_runtime().unwrap();
        let image = flatten_document(rt.background().surface(), rt.editor().document())
            .unwrap()
            .surface;
        let pixels = Pixels::new();
        pixels.set(image.width(), image.height(), image.into_bytes());
        pixels
    }

    fn pen(state: &mut State, points: &[(f64, f64)]) {
        for (i, &(x, y)) in points.iter().enumerate() {
            let phase = if i == 0 { Phase::Down } else { Phase::Move };
            state.ink_event(phase, DocumentPoint::new(x, y).unwrap());
        }
        let &(x, y) = points.last().unwrap();
        state.ink_event(Phase::Up, DocumentPoint::new(x, y).unwrap());
    }

    fn sample(state: &State, x: u32, y: u32) -> [u8; 4] {
        let (pixels, x, y) = if let Some(tile) = state.ink.pending.get(&(x / TILE, y / TILE)) {
            (tile, x % TILE, y % TILE)
        } else {
            (state.captured_pixels.as_ref().unwrap(), x, y)
        };
        pixels
            .with_rgba(|w, _, rgba| {
                let offset = (y * w + x) as usize * 4;
                rgba[offset..offset + 4].try_into().unwrap()
            })
            .unwrap()
    }

    fn assert_frame_equals(state: &State, expected: &Pixels) {
        let base = state.captured_pixels.as_ref().unwrap();
        let (width, _) = base.size();
        let mut displayed = base.with_rgba(|_, _, b| b.to_vec()).unwrap();
        for (&(x, y), tile) in &state.ink.pending {
            tile.with_rgba(|w, _, rgba| {
                let row = w as usize * 4;
                for (dy, r) in rgba.chunks_exact(row).enumerate() {
                    let start = ((y * TILE) as usize * width as usize
                        + (x * TILE) as usize
                        + dy * width as usize)
                        * 4;
                    displayed[start..start + row].copy_from_slice(r);
                }
            })
            .unwrap();
        }
        assert!(expected.with_rgba(|_, _, b| b == displayed).unwrap());
    }

    #[test]
    fn consolidated_4k_frame_shares_one_base_across_undo_and_repeated_redo() {
        let background = Rgba8 {
            red: 244,
            green: 246,
            blue: 250,
            alpha: 255,
        };
        let image = PixelSurface::new(3840, 2160, PixelFormat::Rgba8, background).unwrap();
        let rt = DocumentRuntime::new(
            DocumentId::new(),
            image,
            DipRect::from_xywh(0., 0., 1000., 700.).unwrap(),
            1.,
        )
        .unwrap();
        let mut state = State::with_document_runtime(rt, std::sync::mpsc::channel().0);
        state.enable_broker_previews();
        state.set_capture_pixels(publishable(&state));
        state.activate_tool(EditorTool::Pen);
        state.settings_preferences.editor.pen.smoothing = 0;

        // Include a previously touched tile in the last stroke, so restoration
        // must retain its old mark as well as recover the untouched background.
        pen(&mut state, &[(1250., 1468.5)]);
        pen(
            &mut state,
            &[(25., 80.), (3800., 80.), (3800., 360.), (25., 360.)],
        );
        assert!(state.ink.pending.len() > CONSOLIDATE_AFTER_TILES);
        let first = publishable(&state);
        pen(&mut state, &[(1100., 1468.5), (2700., 1468.5)]);
        let second = publishable(&state);
        let dip = (1920, 1468);
        let drawn = sample(&state, dip.0, dip.1);
        let plain = [244, 246, 250, 255];
        assert_ne!(drawn, plain);
        let second_token = state.document_runtime().unwrap().operation_token();
        assert!(!state.has_current_document_preview(second_token));
        state.set_document_preview_pixels(second_token, second.clone());
        assert!(state.ink.pending.is_empty());
        assert_eq!(sample(&state, dip.0, dip.1), drawn);

        for i in 0..40 {
            state.undo();
            let current = state.document_runtime().unwrap().operation_token();
            state.set_document_preview_pixels(second_token, second.clone());
            if i == 0 {
                assert_frame_equals(&state, &first);
            }
            assert!(state.has_current_document_preview(current));
            assert_eq!(state.ink.pending.len(), 14);
            assert_eq!(
                state.captured_pixels.as_ref().unwrap().signature(),
                second.signature()
            );
            assert_eq!(sample(&state, dip.0, dip.1), plain);
            state.redo();
            let current = state.document_runtime().unwrap().operation_token();
            if i == 0 {
                assert_frame_equals(&state, &second);
            }
            assert!(state.has_current_document_preview(current));
            assert!(state.ink.pending.is_empty());
            assert_eq!(
                state.captured_pixels.as_ref().unwrap().signature(),
                second.signature()
            );
            assert_eq!(sample(&state, dip.0, dip.1), drawn);
        }
    }
}
