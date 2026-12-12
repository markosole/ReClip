//! Pointer-owned ink drafts and sparse image-space preview tiles. Only a completed
//! gesture crosses the document/history boundary.
use super::*;
mod hover;
use runeshot_editor::{
    BlendMode, BrushEraseDraft, EditCommand, HistoryMerge, Node, NodeId, NodeKind, NodeLocation,
    NodeMeta, StrokeNode, StrokeSample,
};
use runeshot_export::{
    FlattenError, InkCoverage, LiveInkTile, PixelFormat, PixelRect, PixelSurface,
    flatten_region_excluding, update_brush_tile,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

mod committed;
mod smoothing;
use smoothing::PenSmoothing;

const TILE: u32 = InkCoverage::TILE_SIDE;
// The reference exporter bounds total scene complexity. Refuse an oversized
// gesture rather than silently dropping its final samples or corrupting history.
const MAX_SAMPLES: usize = 100_000;
type TileKey = (u32, u32);
type Tiles = BTreeMap<TileKey, Pixels>;

#[derive(Debug, Default)]
pub(super) struct InkState {
    broker_previews: bool,
    draft: Option<InkDraft>,
    pub(super) pending: Tiles,
    pub(super) published_crop: Option<DocumentRect>,
    pending_margin: Option<(
        runeshot_editor::HistoryRevision,
        StrokeNode,
        NodeMeta,
        DocumentRect,
    )>,
    committed: committed::PreviewCache,
    eraser: hover::EraserHover,
}

#[derive(Debug)]
struct InkDraft {
    token: DocumentOperationToken,
    tiles: Tiles,
    extent: Option<DocumentRect>,
    kind: Gesture,
}

#[derive(Debug)]
enum Gesture {
    Draw {
        mark: StrokeNode,
        meta: NodeMeta,
        start: Instant,
        smoothing: Option<PenSmoothing>,
        tip_tiles: BTreeSet<TileKey>,
        settled_edges: Option<[f64; 4]>,
        // Each tile keeps the unchanged pixels beneath the mark plus the union
        // of all subpixel samples covered so far. Revisiting never replays ink.
        bases: BTreeMap<TileKey, LiveInkTile>,
    },
    Brush {
        last: Option<DocumentPoint>,
        diameter: f64,
        brush: BrushEraseDraft,
    },
    EraseObject {
        hits: BTreeSet<NodeId>,
        publish_full_frame: bool,
    },
}

impl State {
    /// A resident host services generation-checked full-frame repaints after an edit.
    pub fn enable_broker_previews(&mut self) {
        self.ink.broker_previews = true;
    }
    pub(super) fn cancel_canvas_drafts(&mut self) -> bool {
        self.ink.clear_hover();
        let ink = self.ink.draft.take().is_some();
        let annotation = self.cancel_annotation_drag();
        let object = self.cancel_object_drag();
        let style = self.cancel_style_slider();
        let color = self.cancel_color_sampling();
        ink || annotation || object || style || color
    }

    pub(super) fn drag_document_point(&self, drag: &Drag) -> Option<DocumentPoint> {
        let local = DipPoint::new(f64::from(drag.x), f64::from(drag.y)).ok()?;
        let viewport = self.canvas_local_to_viewport(local)?;
        Some(
            self.document_runtime()?
                .view()
                .canvas()
                .viewport_to_document(viewport),
        )
    }

    pub(super) fn commit_annotation(&mut self, command: EditCommand, label: &'static str) -> bool {
        self.commit_annotation_with_tiles(command, label, None)
    }

    fn commit_annotation_with_tiles(
        &mut self,
        command: EditCommand,
        label: &'static str,
        tiles: Option<Tiles>,
    ) -> bool {
        let base_is_current = tiles.is_some()
            && self.preview_matches_revision()
            && self
                .document_runtime()
                .is_some_and(|rt| rt.canvas_bounds() == rt.editor().document().crop());
        self.ink.pending_margin = None;
        self.remember_committed_preview();
        let Some(runtime) = self.document_runtime.as_mut() else {
            return false;
        };
        let previous_revision = runtime.editor().revision();
        match runtime.execute(command, HistoryMerge::Never) {
            Ok(_) => {
                self.committed_transform_preview = None;
                let summary = runtime.summary();
                if let Some(mut tiles) = tiles {
                    let current = (base_is_current
                        && runtime.canvas_bounds() == runtime.editor().document().crop())
                    .then(|| runtime.editor().revision());
                    self.ink
                        .committed
                        .record_ink(previous_revision, current, &tiles);
                    self.ink.pending.append(&mut tiles);
                    self.ink.committed.current = current;
                }
                self.send_document_runtime_summary(summary);
                self.set_status(label);
                true
            }
            Err(error) => {
                self.set_error(format!("{label}: {error}"));
                false
            }
        }
    }

    /// A broker repaint may arrive in the middle of the following gesture.
    /// Publish matching committed pixels without resetting that gesture or its inspector.
    pub fn set_document_preview_pixels(&mut self, token: DocumentOperationToken, pixels: Pixels) {
        let Some(runtime) = self.document_runtime().filter(|r| r.accepts(token)) else {
            return;
        };
        let bounds = runtime.canvas_bounds();
        let revision = runtime.editor().revision();
        self.preserve_predecessor(&pixels);
        self.ink.published_crop = Some(bounds);
        self.ink.pending_margin = None;
        self.ink.pending.clear();
        self.captured_pixels = Some(pixels);
        self.committed_transform_preview = None;
        self.ink.committed.current = Some(revision);
        self.ink.committed.base_revision = Some(revision);
        self.clear_annotation_previews();
        self.trim_committed_previews();
    }

    pub(super) fn displayed_document_revision(&self) -> Option<runeshot_editor::HistoryRevision> {
        self.ink.committed.current
    }

    pub(super) fn ink_drag(&mut self, drag: &Drag, point: DocumentPoint, tx: &mut Tx) {
        if drag.cancelled() {
            self.ink.draft = None;
            tx.instant();
            return;
        }
        let before = self.ink.draft.as_ref().map(|d| d.tiles.len());
        let draws_margin = self.live_margin_stroke().is_some();
        self.ink_event_with_modifiers(drag.phase, point, tx.mods().ctrl);
        let cursor_changed = if self.active_editor_tool() == EditorTool::Eraser
            && let Some(runtime) = self.document_runtime()
        {
            let viewport = runtime.view().canvas().document_to_viewport(point);
            self.update_eraser_hover(viewport, tx.mods().ctrl)
        } else {
            false
        };
        // Existing Rune Pixels handles notify their subscribed window. A move that
        // only replaces tile bytes can present without rebuilding the editor tree.
        if drag.phase == Phase::Move
            && !cursor_changed
            && !draws_margin
            && self.live_margin_stroke().is_none()
            && before.is_some()
            && before == self.ink.draft.as_ref().map(|d| d.tiles.len())
        {
            tx.live_only();
            return;
        }
        tx.instant();
    }

    #[cfg(test)]
    fn ink_event(&mut self, phase: Phase, point: DocumentPoint) {
        self.ink_event_with_modifiers(phase, point, false);
    }

    fn ink_event_with_modifiers(&mut self, phase: Phase, point: DocumentPoint, ctrl: bool) {
        if phase == Phase::Down {
            self.ink.draft = None;
            let tool = self.active_editor_tool();
            let diameter = self.eraser_diameter();
            let Some(runtime) = self.document_runtime.as_ref() else {
                return;
            };
            let document = runtime.editor().document();
            let start_bounds =
                if tool != EditorTool::Eraser && runeshot_export::canvas_can_expand(document) {
                    runtime.view().canvas().viewport_document_rect()
                } else {
                    runtime.canvas_bounds()
                };
            if !start_bounds.contains_point(point) {
                return;
            }
            let kind = match tool {
                EditorTool::Eraser if ctrl => Gesture::EraseObject {
                    publish_full_frame: false,
                    hits: self
                        .ink
                        .eraser
                        .index(runtime)
                        .pick_in(
                            document,
                            point,
                            NODE_HIT_TOLERANCE_DIPS / runtime.view().canvas().dip_scale(),
                            runtime.canvas_bounds(),
                        )
                        .into_iter()
                        .collect(),
                },
                EditorTool::Eraser => Gesture::Brush {
                    last: None,
                    diameter,
                    brush: BrushEraseDraft::with_index(
                        diameter,
                        self.ink.eraser.index(runtime).clone(),
                    ),
                },
                EditorTool::Pen | EditorTool::Highlighter => {
                    let (style, opacity) = self.drawing_style(tool);
                    Gesture::Draw {
                        mark: StrokeNode {
                            samples: Vec::new(),
                            style,
                        },
                        meta: NodeMeta {
                            opacity,
                            blend_mode: if tool == EditorTool::Highlighter {
                                BlendMode::Multiply
                            } else {
                                BlendMode::Normal
                            },
                            ..NodeMeta::default()
                        },
                        start: Instant::now(),
                        smoothing: PenSmoothing::new(
                            self.drawing_smoothing(tool),
                            runtime.view().canvas().physical_zoom(),
                        ),
                        tip_tiles: BTreeSet::new(),
                        settled_edges: None,
                        bases: BTreeMap::new(),
                    }
                }
                _ => return,
            };
            self.ink.draft = Some(InkDraft {
                token: runtime.operation_token(),
                tiles: Tiles::new(),
                extent: None,
                kind,
            });
            self.ink.eraser.target = None;
        }
        let Some(mut draft) = self.ink.draft.take() else {
            return;
        };
        let Some(runtime) = self.document_runtime().filter(|r| r.accepts(draft.token)) else {
            return;
        };
        let document = runtime.editor().document();
        let update = match &mut draft.kind {
            Gesture::Draw {
                mark,
                meta,
                start,
                smoothing,
                tip_tiles,
                settled_edges,
                bases,
            } => {
                let last = mark.samples.last().copied();
                let changed = last.map(StrokeSample::position) != Some(point);
                if changed {
                    let elapsed = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
                    let sample = StrokeSample::new(point, 1.0, 0.0, 0.0, elapsed)
                        .expect("finite pointer sample");
                    let (settled, tip) = if let Some(smoothing) = smoothing {
                        smoothing.append(&mut mark.samples, sample)
                    } else {
                        let first = mark.samples.len().saturating_sub(1);
                        mark.samples.push(sample);
                        (first..mark.samples.len(), None)
                    };
                    if mark.samples.len() > MAX_SAMPLES {
                        self.set_error(
                            "Stroke exceeds the document render limit. Start a shorter stroke.",
                        );
                        return;
                    }
                    if runeshot_export::canvas_can_expand(document) {
                        for sample in &mark.samples[settled.clone()] {
                            extend_edges(settled_edges, sample.position());
                        }
                        let mut edges = *settled_edges;
                        if let Some((a, b)) = tip {
                            extend_edges(&mut edges, a);
                            extend_edges(&mut edges, b);
                        }
                        draft.extent = edges.and_then(|[l, t, r, b]| {
                            let radius = mark.style.width * 0.5;
                            DocumentRect::from_edges(l - radius, t - radius, r + radius, b + radius)
                                .ok()
                        });
                    }
                    self.paint_draft_segments(
                        mark,
                        meta,
                        bases,
                        &mut draft.tiles,
                        &mark.samples[settled],
                        tip,
                        tip_tiles,
                    )
                } else {
                    Ok(())
                }
            }
            Gesture::Brush {
                last,
                diameter,
                brush,
            } => {
                let from = last.replace(point);
                if from != Some(point)
                    && brush.extend_in(
                        document,
                        from.unwrap_or(point),
                        point,
                        runtime.canvas_bounds(),
                    )
                {
                    let from = from.unwrap_or(point);
                    let radius = *diameter * 0.5 + 1.0;
                    let mut dirty: BTreeSet<_> = tile_keys(
                        runtime,
                        [
                            from.x().min(point.x()) - radius,
                            from.y().min(point.y()) - radius,
                            from.x().max(point.x()) + radius,
                            from.y().max(point.y()) + radius,
                        ],
                    )
                    .filter(|&key| segment_near_tile(from, point, radius, tile_rect(runtime, key)))
                    .collect();
                    extend_filter_damage(runtime, document.nodes(), &BTreeSet::new(), &mut dirty);
                    dirty.into_iter().try_for_each(|key| {
                        let tile = tile_rect(runtime, key);
                        let turns = document.quarter_turns();
                        let previous = match draft.tiles.get(&key).and_then(|pixels| {
                            pixels.with_rgba(|w, h, rgba| {
                                PixelSurface::from_bytes(
                                    w,
                                    h,
                                    w as usize * 4,
                                    PixelFormat::Rgba8,
                                    rgba.to_vec(),
                                )
                            })
                        }) {
                            Some(image) => image?.into_quarter_turns((4 - turns) % 4)?,
                            None => self.committed_tile(runtime, tile)?,
                        };
                        let image = update_brush_tile(
                            runtime.background().surface(),
                            document,
                            tile,
                            brush,
                            [from, point],
                            previous,
                        )?;
                        publish_tile(
                            &mut draft.tiles,
                            key,
                            image.into_quarter_turns(document.quarter_turns())?,
                        );
                        Ok(())
                    })
                } else {
                    Ok(())
                }
            }
            Gesture::EraseObject {
                hits,
                publish_full_frame,
            } => {
                const DEFER_AT_TILES: usize = 25;
                let limit = if self.ink.broker_previews {
                    DEFER_AT_TILES
                } else {
                    usize::MAX
                };
                let mut changed = BTreeSet::new();
                for &id in hits.iter().filter(|_| phase == Phase::Down) {
                    hover::object_damage(runtime, id, &mut changed, limit);
                }
                if !changed.is_empty() && changed.len() < limit {
                    extend_filter_damage(runtime, document.nodes(), hits, &mut changed);
                }
                // The resident document worker already owns the full-frame repaint. Keep the
                // target highlighted through a large press and submit that repaint on release.
                // Standalone Rune scenes can render the same removal directly without a broker.
                if changed.len() >= limit || runtime.canvas_bounds() != document.crop() {
                    *publish_full_frame = true;
                    changed.clear();
                }
                changed.into_iter().try_for_each(|key| {
                    let region = tile_rect(runtime, key);
                    let surface = flatten_region_excluding(
                        runtime.background().surface(),
                        document,
                        region,
                        hits,
                    )?;
                    publish_tile(
                        &mut draft.tiles,
                        key,
                        surface.into_quarter_turns(document.quarter_turns())?,
                    );
                    Ok(())
                })
            }
        };
        if let Err(error) = update {
            self.set_error(format!("Cannot preview annotation: {error}"));
            return;
        }
        if phase != Phase::Up {
            self.ink.draft = Some(draft);
            return;
        }
        let publish_full_frame = matches!(
            draft.kind,
            Gesture::EraseObject {
                publish_full_frame: true,
                ..
            }
        );
        let margin = match &draft.kind {
            Gesture::Draw { mark, meta, .. } => draft
                .extent
                .filter(|extent| extent.intersection(document.crop()) != Some(*extent))
                .map(|extent| (mark.clone(), meta.clone(), extent)),
            _ => None,
        };
        let (command, label) = match draft.kind {
            Gesture::Draw { mark, meta, .. } => {
                let highlight = meta.blend_mode == BlendMode::Multiply;
                let kind = if highlight {
                    NodeKind::Highlight(mark)
                } else {
                    NodeKind::Stroke(mark)
                };
                let mut node = Node::new(NodeId::new(), kind);
                *node.meta_mut() = meta;
                (
                    Some(EditCommand::Insert {
                        location: NodeLocation {
                            parent: None,
                            index: document.nodes().len(),
                        },
                        node,
                    }),
                    if highlight {
                        "Added highlight"
                    } else {
                        "Added pen stroke"
                    },
                )
            }
            Gesture::EraseObject { hits, .. } => (document.erase_command(&hits), "Erased object"),
            Gesture::Brush { brush, .. } => (brush.finish(document), "Erased brush area"),
        };
        if let Some(command) = command
            && self.commit_annotation_with_tiles(
                command,
                label,
                (!publish_full_frame).then_some(draft.tiles),
            )
            && let Some((mark, meta, extent)) = margin
            && let Some(runtime) = self.document_runtime()
        {
            self.ink.pending_margin = Some((runtime.editor().revision(), mark, meta, extent));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_draft_segments(
        &self,
        mark: &StrokeNode,
        meta: &NodeMeta,
        bases: &mut BTreeMap<TileKey, LiveInkTile>,
        tiles: &mut Tiles,
        settled: &[StrokeSample],
        tip: Option<(DocumentPoint, DocumentPoint)>,
        tip_tiles: &mut BTreeSet<TileKey>,
    ) -> Result<(), FlattenError> {
        let runtime = self.document_runtime().expect("draft has live runtime");
        let radius = mark.style.width * 0.5 + 1.0;
        let previous_tip = std::mem::take(tip_tiles);
        let mut dirty = previous_tip.clone();
        let keys = |a: DocumentPoint, b: DocumentPoint| {
            tile_keys(
                runtime,
                [
                    a.x().min(b.x()) - radius,
                    a.y().min(b.y()) - radius,
                    a.x().max(b.x()) + radius,
                    a.y().max(b.y()) + radius,
                ],
            )
            .filter(move |&key| segment_near_tile(a, b, radius, tile_rect(runtime, key)))
        };
        let mut segments_by_tile = BTreeMap::<_, Vec<_>>::new();
        for (i, end) in settled.iter().enumerate() {
            if i == 0 && settled.len() > 1 {
                continue;
            }
            let segment = (settled[i.saturating_sub(1)].position(), end.position());
            for key in keys(segment.0, segment.1) {
                segments_by_tile.entry(key).or_default().push(segment);
            }
        }
        let mut next_tip_tiles = BTreeSet::new();
        if let Some((a, b)) = tip {
            next_tip_tiles.extend(keys(a, b));
        }
        dirty.extend(next_tip_tiles.iter().copied());
        dirty.extend(segments_by_tile.keys().copied());
        for key in dirty {
            let region = tile_rect(runtime, key);
            let tile = match bases.entry(key) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let base = self.committed_tile(runtime, region)?;
                    entry.insert(LiveInkTile::new(region, base)?)
                }
            };
            let Some(output) = tile.update(
                segments_by_tile.get(&key).into_iter().flatten().copied(),
                tip.filter(|_| next_tip_tiles.contains(&key)),
                previous_tip.contains(&key),
                &mark.style,
                meta,
            )?
            else {
                continue;
            };
            publish_tile(
                tiles,
                key,
                output.into_quarter_turns(runtime.editor().document().quarter_turns())?,
            );
        }
        *tip_tiles = next_tip_tiles;
        Ok(())
    }

    fn committed_tile(
        &self,
        runtime: &DocumentRuntime,
        region: PixelRect,
    ) -> Result<PixelSurface, FlattenError> {
        // The CPU pixels already on screen are the cheapest correct base when
        // their generation matches. Recompose locally if another edit is pending.
        let crop = runtime.editor().document().crop();
        if self.preview_matches_revision()
            && let Some(tile) = self.ink.pending.get(&(region.x / TILE, region.y / TILE))
            && let Some(bytes) = tile.with_rgba(|_, _, bytes| bytes.to_vec())
        {
            let (w, h) = tile.size();
            let displayed =
                PixelSurface::from_bytes(w, h, w as usize * 4, PixelFormat::Rgba8, bytes)?;
            return Ok(displayed
                .into_quarter_turns((4 - runtime.editor().document().quarter_turns()) % 4)?);
        }
        if self.preview_matches_revision()
            && runtime.editor().document().quarter_turns() == 0
            && crop.left() == 0.0
            && crop.top() == 0.0
            && self.ink.published_crop.is_none_or(|bounds| bounds == crop)
            && let Some(pixels) = &self.captured_pixels
            && let Some(Some(bytes)) = pixels.with_rgba(|w, h, bytes| {
                if region.x + region.width > w || region.y + region.height > h {
                    return None;
                }
                let row_len = region.width as usize * 4;
                let mut result = Vec::with_capacity(row_len * region.height as usize);
                for y in region.y..region.y + region.height {
                    let offset = (y as usize * w as usize + region.x as usize) * 4;
                    result.extend_from_slice(&bytes[offset..offset + row_len]);
                }
                Some(result)
            })
        {
            return Ok(PixelSurface::from_bytes(
                region.width,
                region.height,
                region.width as usize * 4,
                PixelFormat::Rgba8,
                bytes,
            )?);
        }
        flatten_region_excluding(
            runtime.background().surface(),
            runtime.editor().document(),
            region,
            &BTreeSet::new(),
        )
    }
}

fn extend_edges(edges: &mut Option<[f64; 4]>, point: DocumentPoint) {
    let [l, t, r, b] = edges.get_or_insert([point.x(), point.y(), point.x(), point.y()]);
    *l = l.min(point.x());
    *t = t.min(point.y());
    *r = r.max(point.x());
    *b = b.max(point.y());
}

fn tile_keys(runtime: &DocumentRuntime, bounds: [f64; 4]) -> impl Iterator<Item = TileKey> {
    let crop = runtime.editor().document().crop();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let edges = [
        bounds[0].max(crop.left()).floor() as u32,
        bounds[1].max(crop.top()).floor() as u32,
        bounds[2].min(crop.right()).ceil() as u32,
        bounds[3].min(crop.bottom()).ceil() as u32,
    ];
    let [left, top, right, bottom] = edges;
    let end = if left < right && top < bottom {
        bottom.div_ceil(TILE)
    } else {
        top / TILE
    };
    (top / TILE..end).flat_map(move |y| (left / TILE..right.div_ceil(TILE)).map(move |x| (x, y)))
}

// A visible filter above an erased mark can change pixels in neighboring
// tiles. Follow scene order so consecutive filters propagate that damage.
fn extend_filter_damage(
    runtime: &DocumentRuntime,
    nodes: &[Node],
    excluded: &BTreeSet<NodeId>,
    dirty: &mut BTreeSet<TileKey>,
) {
    let document = runtime.editor().document();
    for node in nodes {
        if !node.meta().visible || excluded.contains(&node.id()) {
            continue;
        }
        let span = match node.kind() {
            NodeKind::Blur(effect) => effect.radius,
            NodeKind::Pixelate(effect) => effect.block_size,
            NodeKind::Group(group) => {
                extend_filter_damage(runtime, group.children(), excluded, dirty);
                continue;
            }
            _ => continue,
        };
        let Some(transform) = document.world_transform(node.id()) else {
            continue;
        };
        let Ok(bounds) = document.world_bounds(node.id()) else {
            continue;
        };
        let rx = span.max(1.0) * (transform.m11.abs() + transform.m21.abs()) + 2.;
        let ry = span.max(1.0) * (transform.m12.abs() + transform.m22.abs()) + 2.;
        let mut extra = BTreeSet::new();
        for &key in dirty.iter() {
            let tile = tile_rect(runtime, key);
            extra.extend(tile_keys(
                runtime,
                [
                    (f64::from(tile.x) - rx).max(bounds.left()),
                    (f64::from(tile.y) - ry).max(bounds.top()),
                    (f64::from(tile.x + tile.width) + rx).min(bounds.right()),
                    (f64::from(tile.y + tile.height) + ry).min(bounds.bottom()),
                ],
            ));
        }
        dirty.append(&mut extra);
    }
}

fn tile_rect(runtime: &DocumentRuntime, (x, y): TileKey) -> PixelRect {
    let surface = runtime.background().surface();
    let (x, y) = (x * TILE, y * TILE);
    PixelRect::new(
        x,
        y,
        TILE.min(surface.width() - x),
        TILE.min(surface.height() - y),
    )
    .expect("nonempty image tile")
}

// Clip the centerline against the tile expanded by the brush radius. This skips
// untouched tiles of long diagonal strokes, even when events are far apart.
fn segment_near_tile(a: DocumentPoint, b: DocumentPoint, r: f64, region: PixelRect) -> bool {
    let mut low: f64 = 0.0;
    let mut high: f64 = 1.0;
    for (start, delta, min, max) in [
        (
            a.x(),
            b.x() - a.x(),
            f64::from(region.x) - r,
            f64::from(region.x + region.width) + r,
        ),
        (
            a.y(),
            b.y() - a.y(),
            f64::from(region.y) - r,
            f64::from(region.y + region.height) + r,
        ),
    ] {
        if delta == 0.0 {
            if !(min..=max).contains(&start) {
                return false;
            }
        } else {
            let t0 = (min - start) / delta;
            let t1 = (max - start) / delta;
            low = low.max(t0.min(t1));
            high = high.min(t0.max(t1));
            if low > high {
                return false;
            }
        }
    }
    true
}

fn publish_tile(tiles: &mut Tiles, key: TileKey, surface: PixelSurface) {
    tiles
        .entry(key)
        .or_default()
        .set(surface.width(), surface.height(), surface.into_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use runeshot_export::{Rgba8, flatten_document};
    use std::sync::mpsc;

    fn editor() -> State {
        editor_with_size(384, 256)
    }

    fn editor_with_size(width: u32, height: u32) -> State {
        let base = PixelSurface::new(
            width,
            height,
            PixelFormat::Rgba8,
            Rgba8 {
                red: 151,
                green: 182,
                blue: 200,
                alpha: 210,
            },
        )
        .unwrap();
        let runtime = DocumentRuntime::new(
            DocumentId::new(),
            base,
            DipRect::from_xywh(12.0, 28.0, 650.0, 450.0).unwrap(),
            1.5,
        )
        .unwrap();
        State::with_document_runtime(runtime, mpsc::channel().0)
    }

    fn point(x: f64, y: f64) -> DocumentPoint {
        DocumentPoint::new(x, y).unwrap()
    }

    fn stroke(state: &mut State, tool: EditorTool, points: &[(f64, f64)]) {
        state.activate_tool(tool);
        let first = points[0];
        state.ink_event(Phase::Down, point(first.0, first.1));
        for &(x, y) in &points[1..] {
            state.ink_event(Phase::Move, point(x, y));
        }
        let last = points[points.len() - 1];
        state.ink_event(Phase::Up, point(last.0, last.1));
        assert!(state.error_message.is_none(), "{:?}", state.error_message);
    }

    #[test]
    fn fast_pen_burst_reaches_the_latest_pointer_in_one_frame_at_high_zoom() {
        let mut state = editor();
        state.show_editor();
        state.activate_tool(EditorTool::Pen);
        let runtime = state.document_runtime().unwrap();
        let base = runtime.background().surface();
        let pixels = Pixels::new();
        pixels.set(base.width(), base.height(), base.bytes().to_vec());
        state.set_document_preview_pixels(runtime.operation_token(), pixels);
        let mut ui = rune::Runtime::new(state, view, (1280., 820.), rune::Env::new(true, 2.));
        ui.frame(0.);
        let canvas = ui
            .state
            .document_runtime
            .as_mut()
            .unwrap()
            .view_mut()
            .canvas_mut();
        canvas
            .set_manual_zoom_around(6., canvas.viewport().center())
            .unwrap();
        ui.invalidate();
        for _ in 0..90 {
            if !ui.frame(1. / 60.) {
                break;
            }
        }
        let route = [
            (93.5, 98.5),
            (211.5, 98.5),
            (151.5, 42.5),
            (115.5, 113.5),
            (256.5, 117.5),
            (130.5, 173.5),
            (105.5, 148.5),
            (220.5, 150.5),
        ];
        let canvas = ui.state.document_runtime().unwrap().view().canvas();
        let screen: Vec<_> = route
            .iter()
            .map(|&(x, y)| {
                let p = canvas.document_to_viewport(point(x, y));
                (ui_scalar(p.x()), ui_scalar(p.y()))
            })
            .collect();
        ui.pointer_move(screen[0].0, screen[0].1);
        ui.pointer_down(screen[0].0, screen[0].1);
        ui.frame(0.);
        // An input device can dispatch many distinct moves between two refreshes.
        for &(x, y) in &screen[1..] {
            ui.pointer_move(x, y);
        }
        ui.frame(1. / 120.);
        let draft = ui.state.ink.draft.as_ref().unwrap();
        let Gesture::Draw { mark, meta, .. } = &draft.kind else {
            panic!("expected Pen");
        };
        assert!(
            mark.samples.len() > route.len(),
            "sparse bends are visibly rounded during the burst"
        );
        let last = mark.samples.last().unwrap().position();
        let &(x, y) = route.last().unwrap();
        assert!((last.x() - x).abs() < 0.001 && (last.y() - y).abs() < 0.001);
        let runtime = ui.state.document_runtime().unwrap();
        let mut reference = runtime.background().surface().clone();
        runeshot_export::paint_stroke(
            &mut reference,
            mark,
            runeshot_editor::Transform2D::IDENTITY,
            meta,
        )
        .unwrap();
        assert_ne!(
            reference.pixel(220, 150).unwrap(),
            runtime.background().surface().pixel(220, 150).unwrap()
        );
        for (&key, pixels) in &draft.tiles {
            let expected = reference.crop(tile_rect(runtime, key)).unwrap();
            pixels
                .with_rgba(|_, _, bytes| assert!(bytes == expected.bytes()))
                .unwrap();
        }
        for key in draft.tiles.keys() {
            assert!(ui.find(&format!("ink-tile-{}-{}", key.0, key.1)).is_some());
        }
        let &(sx, sy) = screen.last().unwrap();
        ui.pointer_up(sx, sy);
        ui.frame(1. / 120.);
        let runtime = ui.state.document_runtime().unwrap();
        assert!(
            reference
                == flatten_document(runtime.background().surface(), runtime.editor().document())
                    .unwrap()
                    .surface
        );
    }

    #[test]
    fn sparse_right_angle_draws_a_visible_curve_before_release() {
        for strength in [0, 100] {
            let mut state = editor();
            state.activate_tool(EditorTool::Pen);
            state.settings_preferences.editor.pen.smoothing = strength;
            state.ink_event(Phase::Down, point(50.5, 90.5));
            state.ink_event(Phase::Move, point(120.5, 90.5));
            state.ink_event(Phase::Move, point(120.5, 180.5));
            let draft = state.ink.draft.as_ref().unwrap();
            let base = state.document_runtime().unwrap().background().surface();
            let marked = |x: u32, y: u32| {
                let tile = &draft.tiles[&(x / TILE, y / TILE)];
                tile.with_rgba(|width, _, data| {
                    let i = ((y % TILE) * width + x % TILE) as usize * 4;
                    let bg = base.pixel(x, y).unwrap();
                    data[i..i + 4] != [bg.red, bg.green, bg.blue, bg.alpha]
                })
                .unwrap()
            };
            assert!(marked(120, 180), "leading tip must reach the pointer");
            assert_eq!(marked(120, 90), strength == 0, "release the old tip");
            assert_eq!(marked(116, 94), strength == 100, "round the bend on screen");
        }
    }

    #[test]
    fn pen_smoothing_reduces_dense_pointer_steps_at_high_zoom() {
        let zoom = 2.41;
        let line = |x: f64| (x - 58.0) / 3.0 + 50.0;
        // Integer screen coordinates, a faster middle section, and a tile boundary.
        let route: Vec<_> = (20..70)
            .chain((72..170).step_by(3))
            .chain(171..220)
            .map(|screen_x| {
                let screen_x = f64::from(screen_x);
                let x = 58.0 + screen_x / zoom;
                let y = (line(x) * zoom + 0.6 * (screen_x * 1.6).sin()).round() / zoom;
                point(x, y)
            })
            .collect();
        let last = *route.last().unwrap();
        let draw = |strength| {
            let mut state = editor();
            state.activate_tool(EditorTool::Pen);
            state.settings_preferences.editor.pen.smoothing = strength;
            let canvas = state
                .document_runtime
                .as_mut()
                .unwrap()
                .view_mut()
                .canvas_mut();
            canvas
                .set_manual_zoom_around(zoom, canvas.viewport().center())
                .unwrap();
            state.ink_event(Phase::Down, route[0]);
            for &point in &route[1..route.len() - 1] {
                state.ink_event(Phase::Move, point);
            }
            state.ink_event(Phase::Up, last);
            let runtime = state.document_runtime().unwrap();
            let document = runtime.editor().document();
            let output = flatten_document(runtime.background().surface(), document)
                .unwrap()
                .surface;
            assert_eq!(state.ink.pending.len(), 2);
            for (&key, pixels) in &state.ink.pending {
                let tile = output.crop(tile_rect(runtime, key)).unwrap();
                pixels
                    .with_rgba(|_, _, bytes| assert_eq!(bytes, tile.bytes()))
                    .unwrap();
            }
            let NodeKind::Stroke(mark) = document.nodes()[0].kind() else {
                panic!("expected Pen");
            };
            mark.samples
                .iter()
                .map(|s| s.position())
                .collect::<Vec<_>>()
        };
        let squared_error = |path: &[DocumentPoint]| {
            path.windows(2)
                .map(|segment| {
                    let [a, b] = [segment[0], segment[1]];
                    let a_error = a.y() - line(a.x());
                    let b_error = b.y() - line(b.x());
                    // Integral of the squared vertical error along this segment.
                    (b.x() - a.x()) * (a_error * a_error + a_error * b_error + b_error * b_error)
                        / 3.0
                })
                .sum::<f64>()
        };
        let unsmoothed = draw(0);
        assert_eq!(unsmoothed, route);
        let medium = draw(60);
        let full = draw(100);
        for path in [&medium, &full] {
            assert_eq!(path[0], route[0]);
            assert_eq!(path.last(), Some(&last));
        }
        let (raw_error, medium_error, full_error) = (
            squared_error(&unsmoothed),
            squared_error(&medium),
            squared_error(&full),
        );
        assert!(
            full_error < medium_error && full_error < 0.2 * raw_error,
            "expected substantially less jitter at 100%: {raw_error}, {medium_error}, {full_error}"
        );
    }

    #[test]
    fn pen_smoothing_pins_endpoints_and_publishes_exact_anti_aliased_pixels() {
        // The sharp reversal crosses a tile boundary. Smoothing can leave pixels of the
        // previous tentative segment uncovered, which must be restored on the next move.
        let raw = [
            (10.0, 42.5),
            (128.25, 42.5),
            (92.0, 44.75),
            (124.5, 62.25),
            (138.5, 64.25),
        ];
        for strength in [0, 60, 100] {
            let mut state = editor();
            state.activate_tool(EditorTool::Pen);
            state.settings_preferences.editor.pen.smoothing = strength;
            state.ink_event(Phase::Down, point(raw[0].0, raw[0].1));
            // Settings belong to the gesture that follows this one.
            state.settings_preferences.editor.pen.smoothing = 100 - strength;
            for (i, &(x, y)) in raw.iter().enumerate().skip(1) {
                state.ink_event(Phase::Move, point(x, y));
                let draft = state.ink.draft.as_ref().unwrap();
                let Gesture::Draw { mark, meta, .. } = &draft.kind else {
                    panic!("Pen must be drawing");
                };
                let raw_samples: Vec<_> = raw[..=i]
                    .iter()
                    .map(|&(x, y)| StrokeSample::new(point(x, y), 1.0, 0.0, 0.0, 0).unwrap())
                    .collect();
                let mut expected = vec![raw_samples[0]];
                for window in raw_samples.windows(3) {
                    window[1]
                        .append_ink_corner(
                            window[0],
                            window[2],
                            f64::from(strength) / 100.0,
                            &mut expected,
                        )
                        .unwrap();
                }
                expected.push(*raw_samples.last().unwrap());
                assert!(
                    mark.samples
                        .iter()
                        .map(|s| s.position())
                        .eq(expected.iter().map(|s| s.position()))
                );
                let runtime = state.document_runtime().unwrap();
                let mut image = runtime.background().surface().clone();
                runeshot_export::paint_stroke(
                    &mut image,
                    mark,
                    runeshot_editor::Transform2D::IDENTITY,
                    meta,
                )
                .unwrap();
                for (&key, pixels) in &draft.tiles {
                    let tile = image.crop(tile_rect(runtime, key)).unwrap();
                    pixels
                        .with_rgba(|_, _, bytes| {
                            assert_eq!(
                                bytes,
                                tile.bytes(),
                                "draft {i}, strength {strength}, tile {key:?}"
                            )
                        })
                        .unwrap();
                }
            }
            let &(x, y) = raw.last().unwrap();
            state.ink_event(Phase::Up, point(x, y));
            let runtime = state.document_runtime().unwrap();
            let output =
                flatten_document(runtime.background().surface(), runtime.editor().document())
                    .unwrap()
                    .surface;
            for (&key, pixels) in &state.ink.pending {
                let tile = output.crop(tile_rect(runtime, key)).unwrap();
                pixels
                    .with_rgba(|_, _, bytes| assert_eq!(bytes, tile.bytes()))
                    .unwrap();
            }
            let alphas: std::collections::BTreeSet<_> = output
                .bytes()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|rgba| rgba[3])
                .collect();
            assert!(
                alphas.len() > 3,
                "the fractional pen edge has several coverage levels"
            );
            state.undo();
            state.redo();
            let runtime = state.document_runtime().unwrap();
            assert_eq!(
                output,
                flatten_document(runtime.background().surface(), runtime.editor().document())
                    .unwrap()
                    .surface
            );
        }
    }

    #[test]
    fn live_tiles_agree_with_committed_raster_for_crossing_highlight_and_dot() {
        let mut state = editor();
        stroke(&mut state, EditorTool::Pen, &[(65.0, 65.0), (197.0, 65.0)]);
        stroke(
            &mut state,
            EditorTool::Highlighter,
            &[(63.0, 65.0), (193.0, 65.0), (65.0, 65.0)],
        );
        stroke(&mut state, EditorTool::Pen, &[(127.0, 127.0)]);
        let runtime = state.document_runtime().unwrap();
        let image = flatten_document(runtime.background().surface(), runtime.editor().document())
            .unwrap()
            .surface;
        assert_eq!(runtime.editor().document().nodes().len(), 3);
        for (&key, tile) in &state.ink.pending {
            let region = tile_rect(runtime, key);
            let expected = image.crop(region).unwrap();
            tile.with_rgba(|_, _, actual| assert_eq!(actual, expected.bytes(), "tile {key:?}"))
                .unwrap();
        }
    }

    #[test]
    fn deferred_whole_object_preview_rejects_late_frames_after_undo_and_redo() {
        let base = PixelSurface::new(
            1024,
            768,
            PixelFormat::Rgba8,
            Rgba8 {
                red: 48,
                green: 52,
                blue: 56,
                alpha: 255,
            },
        )
        .unwrap();
        let pixels = |image: &PixelSurface| {
            let p = Pixels::new();
            p.set(image.width(), image.height(), image.bytes().to_vec());
            p
        };
        let original_pixels = pixels(&base);
        let rt = DocumentRuntime::new(
            DocumentId::new(),
            base,
            DipRect::from_xywh(0., 0., 1024., 768.).unwrap(),
            1.,
        )
        .unwrap();
        let mut state = State::with_document_runtime(rt, mpsc::channel().0);
        state.set_capture_pixels(original_pixels.clone());
        state.enable_broker_previews();
        // The wide mark spans enough tiles to take the resident worker path.
        let mut style = state.drawing_style(EditorTool::Pen).0;
        style.width = 185.;
        let samples = [(85., 85.), (940., 680.), (80., 680.), (940., 85.)]
            .into_iter()
            .map(|(x, y)| StrokeSample::new(point(x, y), 1., 0., 0., 0).unwrap())
            .collect();
        let node = Node::new(
            NodeId::new(),
            NodeKind::Stroke(StrokeNode { samples, style }),
        );
        assert!(state.commit_annotation(
            EditCommand::Insert {
                location: NodeLocation {
                    parent: None,
                    index: 0
                },
                node
            },
            "Test mark"
        ));
        let rt = state.document_runtime().unwrap();
        let marked = pixels(
            &flatten_document(rt.background().surface(), rt.editor().document())
                .unwrap()
                .surface,
        );
        let marked_token = rt.operation_token();
        state.set_document_preview_pixels(marked_token, marked.clone());
        state.activate_tool(EditorTool::Eraser);
        let hit = point(85., 85.);
        state.ink_event_with_modifiers(Phase::Down, hit, true);
        assert!(matches!(
            state.ink.draft.as_ref().unwrap().kind,
            Gesture::EraseObject {
                publish_full_frame: true,
                ..
            }
        ));
        assert!(state.ink.draft.as_ref().unwrap().tiles.is_empty());
        state.ink_event_with_modifiers(Phase::Up, hit, true);
        let erased_token = state.document_runtime().unwrap().operation_token();
        assert!(!state.has_current_document_preview(erased_token));
        state.undo();
        let restored = state.document_runtime().unwrap().operation_token();
        state.set_document_preview_pixels(erased_token, original_pixels.clone());
        assert!(state.has_current_document_preview(restored));
        let expected = marked.with_rgba(|_, _, bytes| bytes.to_vec()).unwrap();
        state
            .captured_pixels
            .as_ref()
            .unwrap()
            .with_rgba(|_, _, actual| assert!(actual == expected))
            .unwrap();
        state.redo();
        let redone = state.document_runtime().unwrap().operation_token();
        state.set_document_preview_pixels(marked_token, marked);
        assert!(!state.has_current_document_preview(redone));
        state.set_document_preview_pixels(redone, original_pixels.clone());
        assert!(state.has_current_document_preview(redone));
        let expected = original_pixels
            .with_rgba(|_, _, bytes| bytes.to_vec())
            .unwrap();
        state
            .captured_pixels
            .as_ref()
            .unwrap()
            .with_rgba(|_, _, actual| assert!(actual == expected))
            .unwrap();
    }

    #[test]
    fn unchanged_click_erase_and_cancel_preserve_revision_and_background() {
        let mut state = editor();
        stroke(&mut state, EditorTool::Pen, &[(64.0, 64.0)]);
        let runtime = state.document_runtime().unwrap();
        let saved = runtime.operation_token();
        let bg = runtime.background().clone();
        state.activate_tool(EditorTool::Eraser);
        state.ink_event(Phase::Down, point(64.0, 64.0));
        assert!(!state.ink.draft.as_ref().unwrap().tiles.is_empty());
        assert_eq!(state.document_runtime().unwrap().operation_token(), saved);
        assert!(state.cancel_canvas_drafts());
        state.ink_event(Phase::Up, point(64.0, 64.0));
        stroke(&mut state, EditorTool::Eraser, &[(250.0, 220.0)]);
        assert_eq!(state.document_runtime().unwrap().operation_token(), saved);
        stroke(&mut state, EditorTool::Eraser, &[(64.0, 64.0)]);
        let region = tile_rect(state.document_runtime().unwrap(), (0, 0));
        state.ink.pending[&(0, 0)]
            .with_rgba(|_, _, bytes| assert_eq!(bytes, bg.surface().crop(region).unwrap().bytes()))
            .unwrap();
        state.undo();
        assert_eq!(
            state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()
                .len(),
            1
        );
    }

    #[test]
    fn partial_sweep_previews_the_committed_cut_and_undo_restores_both_ends() {
        let mut state = editor();
        stroke(&mut state, EditorTool::Pen, &[(22., 104.), (360., 104.)]);
        stroke(
            &mut state,
            EditorTool::Highlighter,
            &[(24., 104.), (359., 104.)],
        );
        let image = |s: &State| {
            let runtime = s.document_runtime().unwrap();
            flatten_document(runtime.background().surface(), runtime.editor().document())
                .unwrap()
                .surface
        };
        let before = image(&state);
        let saved = state.document_runtime().unwrap().operation_token();
        let revision = state.undo_count();
        state.activate_tool(EditorTool::Eraser);
        state.ink_event(Phase::Down, point(127., 64.));
        state.ink_event(Phase::Move, point(127., 150.));
        assert_eq!(state.document_runtime().unwrap().operation_token(), saved);
        let tiles = state.ink.draft.as_ref().unwrap().tiles.clone();
        assert!(tiles.contains_key(&(0, 0)) && tiles.contains_key(&(1, 0)));
        state.ink_event(Phase::Up, point(127., 150.));
        assert_eq!(state.undo_count(), revision + 1);
        let after = image(&state);
        let runtime = state.document_runtime().unwrap();
        let document = runtime.editor().document();
        let top = document.nodes().last().unwrap().id();
        let (bounds, footprint) = runeshot_export::target_footprint(document, top, 1.0)
            .unwrap()
            .unwrap();
        let footprint_alpha = |x: f64| {
            let col =
                ((x - bounds.left()) / bounds.size().width() * f64::from(footprint.width())) as u32;
            let row = ((104.0 - bounds.top()) / bounds.size().height()
                * f64::from(footprint.height())) as u32;
            footprint.pixel(col, row).unwrap().alpha
        };
        assert_eq!(
            footprint_alpha(127.0),
            0,
            "Ctrl target feedback preserves the existing cut"
        );
        assert!(footprint_alpha(65.0) > 0 && footprint_alpha(300.0) > 0);
        assert_eq!(
            after.pixel(127, 104).unwrap(),
            runtime.background().surface().pixel(127, 104).unwrap()
        );
        for x in [40, 101, 153, 333] {
            assert_eq!(after.pixel(x, 104).unwrap(), before.pixel(x, 104).unwrap());
        }
        for (key, tile) in tiles {
            let expected = after.crop(tile_rect(runtime, key)).unwrap();
            tile.with_rgba(|_, _, actual| assert_eq!(actual, expected.bytes()))
                .unwrap();
        }
        state.undo();
        assert!(image(&state) == before);
        state.redo();
        assert!(image(&state) == after);
    }

    #[test]
    fn quarter_turn_swaps_cropped_dimensions_and_rotates_live_ink_tiles() {
        for turns in 1..=3 {
            let mut state = editor();
            let before = state.document_runtime().unwrap().editor().document().crop();
            let crop = DocumentRect::from_xywh(128.0, 64.0, 128.0, 64.0).unwrap();
            assert!(state.commit_annotation(
                EditCommand::SetCropOrientation {
                    before: (before, 0),
                    after: (crop, turns)
                },
                "Crop"
            ));
            stroke(&mut state, EditorTool::Pen, &[(152.0, 75.0), (174.0, 85.0)]);
            let runtime = state.document_runtime().unwrap();
            let out = flatten_document(runtime.background().surface(), runtime.editor().document())
                .unwrap()
                .surface;
            let mut tile = state.ink.pending[&(1, 0)]
                .with_rgba(|w, h, bytes| {
                    PixelSurface::from_bytes(
                        w,
                        h,
                        w as usize * 4,
                        PixelFormat::Rgba8,
                        bytes.to_vec(),
                    )
                    .unwrap()
                })
                .unwrap();
            // The crop occupies the bottom half of the unrotated 128 px tile.
            let sub = match turns {
                1 => PixelRect::new(0, 0, 64, 128),
                2 => PixelRect::new(0, 0, 128, 64),
                _ => PixelRect::new(64, 0, 64, 128),
            }
            .unwrap();
            tile = tile.crop(sub).unwrap();
            assert!(
                tile.bytes() == out.bytes(),
                "wrong live tile for quarter turn {turns}"
            );
            let projected = screen_rect(runtime.view().canvas(), crop);
            let ratio = f64::from(projected[2] / projected[3]);
            assert!((ratio - f64::from(out.width()) / f64::from(out.height())).abs() < 1e-5);
        }
    }

    #[test]
    fn rotated_non_square_crop_draw_and_erase_use_the_visible_image_point() {
        let mut state = editor();
        state.show_editor();
        let before = state.document_runtime().unwrap().editor().document().crop();
        let crop = DocumentRect::from_xywh(80.0, 96.0, 144.0, 64.0).unwrap();
        assert!(state.commit_annotation(
            EditCommand::SetCropOrientation {
                before: (before, 0),
                after: (crop, 1)
            },
            "Crop and rotate"
        ));
        let runtime = state.document_runtime().unwrap();
        let flatten = |runtime: &DocumentRuntime| {
            flatten_document(runtime.background().surface(), runtime.editor().document())
                .unwrap()
                .surface
        };
        let original = flatten(runtime);
        let pixels = Pixels::new();
        pixels.set(
            original.width(),
            original.height(),
            original.bytes().to_vec(),
        );
        state.set_document_preview_pixels(runtime.operation_token(), pixels);
        state.set_fit();
        state.activate_tool(EditorTool::Pen);
        let mut ui = rune::Runtime::new(state, view, (1280.0, 780.0), rune::Env::new(true, 1.5));
        ui.on_key = Some(app_key);
        ui.frame(0.0);
        for _ in 0..180 {
            if !ui.frame(1.0 / 60.0) {
                ui.frame(1.0 / 60.0);
                break;
            }
        }
        let runtime = ui.state.document_runtime().unwrap();
        let origin = point(120.0, 112.0);
        let screen = runtime.view().canvas().document_to_viewport(origin);
        let (x, y) = (ui_scalar(screen.x()), ui_scalar(screen.y()));
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.frame(0.0);
        assert!(ui.state.ink.draft.is_some(), "press starts a Pencil draft");
        ui.pointer_up(x, y);
        ui.frame(0.0);
        let runtime = ui.state.document_runtime().unwrap();
        let node = runtime
            .editor()
            .document()
            .nodes()
            .last()
            .expect("press placed a node");
        let NodeKind::Stroke(stroke) = node.kind() else {
            panic!("press did not place a pen dot");
        };
        let local = stroke.samples[0].position();
        assert!((local.x() - origin.x()).abs() < 0.02 && (local.y() - origin.y()).abs() < 0.02);
        assert_ne!(
            flatten(runtime).pixel(47, 40).unwrap(),
            original.pixel(47, 40).unwrap()
        );
        ui.state.activate_tool(EditorTool::Eraser);
        ui.frame(0.0);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.0);
        assert!(flatten(ui.state.document_runtime().unwrap()) == original);
    }

    #[test]
    #[ignore = "release timing probe for eight captured pointer updates per display frame"]
    fn fast_pen_dispatches_eight_moves_per_4k_frame() {
        let mut state = editor_with_size(3840, 2160);
        state.show_editor();
        state.activate_tool(EditorTool::Pen);
        state.set_fit();
        let runtime = state.document_runtime().unwrap();
        let base = runtime.background().surface();
        let pixels = Pixels::new();
        pixels.set(base.width(), base.height(), base.bytes().to_vec());
        state.set_document_preview_pixels(runtime.operation_token(), pixels);
        let mut ui = rune::Runtime::new(state, view, (1600., 960.), rune::Env::new(true, 2.));
        for _ in 0..90 {
            if !ui.frame(1. / 60.) {
                break;
            }
        }
        let (cx, cy) = ui.find("capture-canvas").unwrap();
        ui.pointer_move(cx, cy);
        ui.pointer_down(cx, cy);
        ui.frame(0.);
        let mut timings = Vec::new();
        let mut end = (cx, cy);
        for frame in 0..120 {
            let started = Instant::now();
            for offset in 0..8 {
                let n = (frame * 8 + offset + 1) as f32;
                end = (cx + 144. * (n * 0.049).sin(), cy + 70. * (n * 0.078).sin());
                ui.pointer_move(end.0, end.1);
            }
            ui.frame(1. / 120.);
            timings.push(started.elapsed());
        }
        ui.pointer_up(end.0, end.1);
        ui.frame(1. / 120.);
        let runtime = ui.state.document_runtime().unwrap();
        let NodeKind::Stroke(stroke) = runtime.editor().document().nodes().last().unwrap().kind()
        else {
            panic!("no stroke");
        };
        let expected = runtime
            .view()
            .canvas()
            .viewport_to_document(DipPoint::new(f64::from(end.0), f64::from(end.1)).unwrap());
        let last = stroke.samples.last().unwrap().position();
        assert!((last.x() - expected.x()).abs() < 0.01);
        assert!((last.y() - expected.y()).abs() < 0.01);
        timings.sort_unstable();
        let p95 = timings[113].as_secs_f64() * 1000.;
        println!("4K Pencil, eight queued moves per CPU frame at 200% DPI, p95 {p95:.3} ms");
        assert!(p95 < 16.7);
    }

    #[test]
    #[ignore = "release timing probe for repeated edits to a single ink tile"]
    fn five_thousand_pointer_samples_in_one_tile() {
        let mut state = editor();
        state.activate_tool(EditorTool::Pen);
        state.ink_event(Phase::Down, point(65.0, 65.0));
        let mut timings = Vec::with_capacity(5000);
        let mut last = point(65.0, 65.0);
        for i in 0..5000 {
            let phase = f64::from(i) * 0.071;
            last = point(
                64.0 + 55.0 * phase.sin(),
                64.0 + 48.0 * (phase * 0.753).cos(),
            );
            let begin = Instant::now();
            state.ink_event(Phase::Move, last);
            timings.push(begin.elapsed());
        }
        for (name, interval) in [("first", 0..1000), ("last", 4000..5000)] {
            timings[interval.clone()].sort_unstable();
            let ms = timings[interval.start + 949].as_secs_f64() * 1000.0;
            println!("{name} 1000 updates to one tile, Pencil p95 = {ms:.3} ms");
            assert!(ms < 16.7);
        }
        let commit = Instant::now();
        state.ink_event(Phase::Up, last);
        println!(
            "5,001 pointer samples, stroke history commit = {:.3} ms",
            commit.elapsed().as_secs_f64() * 1000.0
        );
        let runtime = state.document_runtime().unwrap();
        let document = runtime.editor().document();
        let NodeKind::Stroke(stroke) = document.nodes()[0].kind() else {
            panic!("no stroke");
        };
        assert_eq!(stroke.samples.last().unwrap().position(), last);
        assert!(
            stroke.samples.len() < 5001,
            "dense input should be averaged"
        );
        assert_eq!(state.ink.pending.len(), 1);
        let tile = flatten_document(runtime.background().surface(), document)
            .unwrap()
            .surface
            .crop(tile_rect(runtime, (0, 0)))
            .unwrap();
        state.ink.pending[&(0, 0)]
            .with_rgba(|_, _, pixels| assert!(pixels == tile.bytes()))
            .unwrap();
    }

    #[test]
    fn displayed_base_and_tiles_match_export_through_fast_edits_undo_redo_and_branching() {
        fn exported(state: &State) -> PixelSurface {
            let r = state.document_runtime().unwrap();
            flatten_document(r.background().surface(), r.editor().document())
                .unwrap()
                .surface
        }
        fn pixels(image: PixelSurface) -> Pixels {
            let pixels = Pixels::new();
            pixels.set(image.width(), image.height(), image.into_bytes());
            pixels
        }
        fn verify(state: &State) {
            let runtime = state.document_runtime().unwrap();
            assert!(state.has_current_document_preview(runtime.operation_token()));
            let expected = exported(state);
            let actual = state
                .captured_pixels
                .as_ref()
                .unwrap()
                .with_rgba(|_, _, b| b.to_vec())
                .unwrap();
            let mut visible = PixelSurface::from_bytes(
                expected.width(),
                expected.height(),
                expected.width() as usize * 4,
                PixelFormat::Rgba8,
                actual,
            )
            .unwrap();
            for (&(x, y), surface) in &state.ink.pending {
                let tile = surface
                    .with_rgba(|w, h, bytes| {
                        PixelSurface::from_bytes(
                            w,
                            h,
                            w as usize * 4,
                            PixelFormat::Rgba8,
                            bytes.to_vec(),
                        )
                    })
                    .unwrap()
                    .unwrap();
                visible
                    .blit(
                        &tile,
                        i64::from(x * TILE),
                        i64::from(y * TILE),
                        runeshot_export::BlitMode::Copy,
                    )
                    .unwrap();
            }
            assert!(
                visible.bytes() == expected.bytes(),
                "incorrect visible revision {:?}",
                runtime.editor().revision()
            );
        }

        let mut state = editor();
        state.set_capture_pixels(pixels(exported(&state)));
        verify(&state);
        let old = state.document_runtime().unwrap().operation_token();
        stroke(&mut state, EditorTool::Pen, &[(10., 80.), (280., 80.)]);
        verify(&state);
        stroke(
            &mut state,
            EditorTool::Highlighter,
            &[(130., 48.), (130., 100.)],
        );
        verify(&state);
        let current = state.document_runtime().unwrap().operation_token();
        state.set_document_preview_pixels(current, pixels(exported(&state)));
        stroke(&mut state, EditorTool::Eraser, &[(130., 80.), (220., 80.)]);
        verify(&state);
        state.set_document_preview_pixels(old, Pixels::new());
        for _ in 0..3 {
            state.undo();
            verify(&state);
        }
        for _ in 0..3 {
            state.redo();
            verify(&state);
        }
        state.undo();
        stroke(&mut state, EditorTool::Pen, &[(130., 180.), (250., 211.)]);
        verify(&state);
        assert_eq!(state.redo_count(), 0);
        state.undo();
        verify(&state);
        state.redo();
        verify(&state);

        // The crop changes the display while the worker is still busy. A fresh
        // stroke can preview its touched tiles, but the resulting whole frame
        // must stay unverified until the worker publishes or Undo returns to a cache hit.
        let before = state.document_runtime().unwrap().editor().document().crop();
        let after = DocumentRect::from_xywh(20., 20., 270., 200.).unwrap();
        state.commit_annotation(EditCommand::SetCrop { before, after }, "Crop");
        stroke(&mut state, EditorTool::Pen, &[(160., 90.), (175., 118.)]);
        assert!(
            !state
                .has_current_document_preview(state.document_runtime().unwrap().operation_token())
        );
        state.undo();
        state.undo();
        verify(&state);
    }

    #[test]
    fn evicted_display_revision_requests_a_refresh_and_accepts_only_current_pixels() {
        let mut state = editor();
        let runtime = state.document_runtime().unwrap();
        let source = runtime.background().surface();
        let pixels = Pixels::new();
        pixels.set(source.width(), source.height(), source.bytes().to_vec());
        let initial_token = runtime.operation_token();
        state.set_capture_pixels(pixels.clone());
        for i in 0..40 {
            stroke(&mut state, EditorTool::Pen, &[(20. + f64::from(i), 28.)]);
        }
        for _ in 0..39 {
            state.undo();
        }
        assert!(
            !state
                .has_current_document_preview(state.document_runtime().unwrap().operation_token())
        );
        state.undo();
        assert!(
            state.has_current_document_preview(state.document_runtime().unwrap().operation_token())
        );
        state.redo();
        let r = state.document_runtime().unwrap();
        let now = r.operation_token();
        let image = flatten_document(r.background().surface(), r.editor().document())
            .unwrap()
            .surface;
        let current = Pixels::new();
        current.set(image.width(), image.height(), image.into_bytes());
        state.set_document_preview_pixels(initial_token, pixels.clone());
        assert!(!state.has_current_document_preview(now));
        state.set_document_preview_pixels(now, current);
        assert!(state.has_current_document_preview(now));
    }

    #[test]
    fn broker_deliveries_never_reopen_or_cancel_the_current_draft() {
        let mut state = editor();
        let old = state.document_runtime().unwrap().operation_token();
        stroke(&mut state, EditorTool::Pen, &[(8.0, 8.0)]);
        state.ink_event(Phase::Down, point(70.0, 30.0));
        state.set_document_preview_pixels(old, Pixels::new());
        assert!(!state.ink.pending.is_empty());
        let current = state.document_runtime().unwrap().operation_token();
        state.set_document_preview_pixels(current, Pixels::new());
        assert!(state.ink.pending.is_empty());
        assert!(state.ink.draft.is_some());
        state.ink_event(Phase::Up, point(75.0, 30.0));
        assert_eq!(
            state
                .document_runtime()
                .unwrap()
                .editor()
                .document()
                .nodes()
                .len(),
            2
        );
    }

    #[test]
    fn warm_ink_commit_undo_and_redo_notify_broker_after_visible_pixels_are_complete() {
        let mut state = editor();
        let (send, receive) = mpsc::channel();
        state.attach_intent_sender(send);
        let base = state.document_runtime().unwrap().background().surface();
        let pixels = Pixels::new();
        pixels.set(base.width(), base.height(), base.bytes().to_vec());
        state.set_capture_pixels(pixels);
        stroke(&mut state, EditorTool::Pen, &[(8., 8.), (23., 16.)]);
        state.undo();
        state.redo();
        let changes = receive
            .try_iter()
            .filter_map(|event| match event {
                UiIntent::DocumentRuntimeChanged {
                    preview_current, ..
                } => Some(preview_current),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(changes, [true; 3]);
    }
}

impl InkState {
    pub(super) fn clear_hover(&mut self) {
        self.eraser.clear();
    }

    pub(super) fn has_brush_cursor(&self) -> bool {
        self.eraser.visible()
    }
}

pub(super) fn screen_rect(canvas: &CanvasTransform, rect: DocumentRect) -> [f32; 4] {
    let projected = canvas.document_rect_to_viewport(rect);
    let viewport = canvas.viewport();
    [
        ui_scalar(projected.left() - viewport.left()),
        ui_scalar(projected.top() - viewport.top()),
        ui_scalar(projected.size().width()),
        ui_scalar(projected.size().height()),
    ]
}

impl State {
    fn live_margin_stroke(&self) -> Option<(&StrokeNode, &NodeMeta, DocumentRect)> {
        let rt = self.document_runtime()?;
        let crop = rt.editor().document().crop();
        let draft = self
            .ink
            .draft
            .as_ref()
            .filter(|draft| rt.accepts(draft.token))?;
        let extent = draft.extent?;
        if extent.intersection(crop) == Some(extent) {
            return None;
        }
        match &draft.kind {
            Gesture::Draw { mark, meta, .. }
                if meta.opacity.get() > 0.0 && mark.style.color.alpha() > 0.0 =>
            {
                Some((mark, meta, extent))
            }
            _ => None,
        }
    }

    pub(super) fn live_ink_bounds(&self, bounds: DocumentRect) -> DocumentRect {
        self.live_margin_stroke()
            .and_then(|(_, _, extent)| runeshot_export::include_canvas_bounds(bounds, extent).ok())
            .unwrap_or(bounds)
    }

    pub(super) fn ink_margin_overlay(&self) -> Option<El> {
        let rt = self.document_runtime()?;
        let crop = rt.editor().document().crop();
        let canvas = rt.view().canvas();
        let visible = canvas.viewport_document_rect();
        let pending = self
            .ink
            .pending_margin
            .as_ref()
            .filter(|(revision, ..)| {
                rt.editor().revision() == *revision && !self.preview_matches_revision()
            })
            .map(|(_, mark, meta, extent)| (mark, meta, *extent));
        let active = self.live_margin_stroke();
        if pending.is_none() && active.is_none() {
            return None;
        }
        let mut layer = el()
            .key("ink-margin-preview")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .instant_changes()
            .a11y_hidden();
        for (index, (mark, meta, extent)) in pending.into_iter().chain(active).enumerate() {
            let bounds = runeshot_export::include_canvas_bounds(crop, extent).ok()?;
            for (band, rect) in runeshot_export::canvas_margins(bounds, crop).enumerate() {
                let Some(rect) = rect.intersection(visible) else {
                    continue;
                };
                let [x, y, w, h] = screen_rect(canvas, rect);
                let mut points: Vec<_> = mark
                    .samples
                    .iter()
                    .map(|sample| {
                        let p = canvas.document_to_viewport(sample.position());
                        [
                            ui_scalar(p.x() - canvas.viewport().left()) - x,
                            ui_scalar(p.y() - canvas.viewport().top()) - y,
                        ]
                    })
                    .collect();
                if points.len() == 1 {
                    points.push(points[0]);
                }
                let color = tokens::annotation_color(mark.style.color);
                layer = layer.child(
                    rune::canvas(rune::Shape::new().stroke(
                        points,
                        ui_scalar(mark.style.width * canvas.dip_scale()),
                        color.alpha(1.0),
                    ))
                    .key(format!("ink-margin-{index}-{band}"))
                    .absolute(x, y)
                    .size(w, h)
                    .clip_rounded(0.0)
                    .layer_opacity(meta.opacity.get() * mark.style.color.alpha())
                    .instant_changes()
                    .a11y_hidden(),
                );
            }
        }
        Some(layer)
    }

    pub(super) fn ink_overlay(&self, palette: &Palette) -> Option<El> {
        let runtime = self.document_runtime()?;
        let active = self.ink.draft.as_ref().map(|d| &d.tiles);
        if self.ink.pending.is_empty()
            && active.is_none_or(BTreeMap::is_empty)
            && self.ink.eraser.target.is_none()
        {
            return None;
        }
        let canvas = runtime.view().canvas();
        let crop = runtime.editor().document().crop();
        let [left, top, width, height] = screen_rect(canvas, crop);
        let [vw, vh] = self.canvas_viewport_size()?;
        if vw <= 0.0 || vh <= 0.0 || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let scale = pixel_paint_scale(width, height, vw, vh);
        let mut layer = el()
            .key("ink-preview")
            // Undo/redo replaces committed pixels on this frame, including when
            // removing the last overlay over the captured base.
            .transition(Transition::none())
            .a11y_hidden()
            .absolute(left, top)
            .size(width / scale, height / scale)
            .min_w(width / scale)
            .min_h(height / scale)
            .origin(0.0, 0.0)
            .scale(scale)
            .clip_rounded(0.0)
            .instant_changes();
        let (columns, rows) = checker_grid(width, height);
        let cell = [
            width / (f32::from(columns) * scale),
            height / (f32::from(rows) * scale),
        ];
        // Pending and active tiles are opaque replacements of the visual
        // composition, including the checkerboard behind transparent pixels.
        // Emit only the newest version of each tile.
        for (key, pixels) in self
            .ink
            .pending
            .iter()
            .filter(|(k, _)| active.is_none_or(|m| !m.contains_key(k)))
            .chain(active.into_iter().flat_map(BTreeMap::iter))
        {
            let rect = tile_rect(runtime, *key);
            let area = DocumentRect::from_xywh(
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            )
            .expect("valid image tile");
            let [px, py, pw, ph] = screen_rect(canvas, area);
            let (x, y, w, h) = (
                (px - left) / scale,
                (py - top) / scale,
                pw / scale,
                ph / scale,
            );
            if x * scale + left >= vw
                || (x + w) * scale + left <= 0.0
                || y * scale + top >= vh
                || (y + h) * scale + top <= 0.0
            {
                continue;
            }
            let mut tile = el()
                .key(format!("ink-tile-{}-{}", key.0, key.1))
                .absolute(x, y)
                .size(w, h)
                .min_w(w)
                .min_h(h)
                .clip_rounded(0.0)
                .fill(palette.transparency_base)
                .instant_changes()
                .a11y_hidden();
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            let (c0, c1, r0, r1) = (
                (x / cell[0]).floor() as u16,
                ((x + w) / cell[0]).ceil() as u16,
                (y / cell[1]).floor() as u16,
                ((y + h) / cell[1]).ceil() as u16,
            );
            for row in r0..rows.min(r1) {
                for col in c0..columns.min(c1) {
                    if (row + col) % 2 == 0 {
                        continue;
                    }
                    let cx = f32::from(col) * cell[0] - x;
                    let cy = f32::from(row) * cell[1] - y;
                    let l = cx.max(0.0);
                    let t = cy.max(0.0);
                    tile = tile.child(
                        el().absolute(l, t)
                            .size(
                                ((cx + cell[0]).min(w) - l).max(0.0),
                                ((cy + cell[1]).min(h) - t).max(0.0),
                            )
                            .fill(palette.transparency_alternate)
                            .a11y_hidden(),
                    );
                }
            }
            layer = layer.child(
                tile.child(
                    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .pixels_fit(pixels, SurfaceFit::Fill)
                        .a11y_hidden(),
                ),
            );
        }
        if let Some(target) = self.eraser_target_overlay([left, top], scale) {
            layer = layer.child(target);
        }
        Some(layer)
    }
}
