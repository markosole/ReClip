use super::{
    BTreeSet, Color, DipPoint, DocumentOperationToken, DocumentRect, DocumentRuntime, EditorTool,
    El, Gesture, NODE_HIT_TOLERANCE_DIPS, NodeId, NodeKind, PixelSurface, Pixels, State,
    SurfaceFit, TileKey, Tx, el, screen_rect, segment_near_tile, tile_keys, tile_rect, tokens,
    ui_scalar,
};
use runeshot_editor::EraserPickIndex;
use std::collections::VecDeque;

/// Bound a small group of contiguous samples at a time. A 4K diagonal should
/// repaint a narrow strip, not every tile enclosed by its two endpoints.
pub(super) fn object_damage(
    runtime: &DocumentRuntime,
    id: NodeId,
    dirty: &mut BTreeSet<TileKey>,
    limit: usize,
) {
    let document = runtime.editor().document();
    let Some(node) = document.node(id) else {
        return;
    };
    let Some(world) = document.world_transform(id) else {
        return;
    };
    let stroke = match node.kind() {
        NodeKind::Stroke(s) | NodeKind::Highlight(s) => Some(s),
        _ => None,
    };
    if let Some(stroke) = stroke {
        let join_extent = if stroke.style.join == runeshot_editor::LineJoin::Miter {
            2.0
        } else {
            0.5
        };
        let radius = stroke.style.width
            * join_extent
            * world.m11.hypot(world.m12).hypot(world.m21.hypot(world.m22))
            + 1.0;
        let Some(first) = stroke.samples.first() else {
            return;
        };
        let mut previous = world.apply(first.position());
        for chunk in stroke.samples.chunks(32) {
            if dirty.len() >= limit {
                break;
            }
            let mut bounds = [previous.x(), previous.y(), previous.x(), previous.y()];
            for sample in chunk {
                let p = world.apply(sample.position());
                bounds = [
                    bounds[0].min(p.x()),
                    bounds[1].min(p.y()),
                    bounds[2].max(p.x()),
                    bounds[3].max(p.y()),
                ];
            }
            let end = world.apply(chunk.last().unwrap().position());
            let [l, t, r, b] = bounds;
            dirty.extend(
                tile_keys(runtime, [l - radius, t - radius, r + radius, b + radius])
                    .filter(|&key| {
                        (stroke.samples.len() > 2 && chunk.len() > 1)
                            || segment_near_tile(previous, end, radius, tile_rect(runtime, key))
                    })
                    .take(limit),
            );
            previous = end;
        }
    } else {
        let bounds = match node.kind() {
            NodeKind::Rectangle(_)
            | NodeKind::Ellipse(_)
            | NodeKind::Line(_)
            | NodeKind::Arrow(_) => node.meta().transform.inverse().and_then(|inverse| {
                runeshot_export::annotation_bounds(node, inverse.then(world))
                    .ok()
                    .flatten()
            }),
            _ => node
                .local_bounds()
                .ok()
                .map(|bounds| world.map_rect(bounds)),
        };
        let Some(b) = bounds else {
            return;
        };
        dirty.extend(
            tile_keys(
                runtime,
                [
                    b.left() - 1.0,
                    b.top() - 1.0,
                    b.right() + 1.0,
                    b.bottom() + 1.0,
                ],
            )
            .take(limit),
        );
    }
}

#[derive(Debug)]
struct Target {
    id: NodeId,
    token: DocumentOperationToken,
    scale: f64,
    area: DocumentRect,
    pixels: Pixels,
}

pub(super) struct EraserHover {
    position: rune::Live<[f32; 2]>,
    mode: Option<bool>,
    pub(super) ctrl: bool,
    pub(super) target: Option<NodeId>,
    index: Option<(DocumentOperationToken, EraserPickIndex)>,
    footprints: VecDeque<Target>,
}

impl std::fmt::Debug for EraserHover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EraserHover")
            .field("position", &self.position.get())
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl Default for EraserHover {
    fn default() -> Self {
        Self {
            position: rune::Live::new([0., 0.]),
            mode: None,
            ctrl: false,
            target: None,
            index: None,
            footprints: VecDeque::new(),
        }
    }
}

impl EraserHover {
    pub(super) fn visible(&self) -> bool {
        self.mode.is_some()
    }
    pub(super) fn clear(&mut self) {
        self.target = None;
        self.mode = None;
    }

    pub(super) fn index(&mut self, runtime: &DocumentRuntime) -> &EraserPickIndex {
        let token = runtime.operation_token();
        if self.index.as_ref().is_none_or(|(t, _)| *t != token) {
            self.index = Some((token, EraserPickIndex::new(runtime.editor().document())));
            self.footprints.clear();
        }
        &self
            .index
            .as_ref()
            .expect("index initialized for current document")
            .1
    }

    fn remember_target(&mut self, runtime: &DocumentRuntime, id: NodeId) {
        let token = runtime.operation_token();
        let canvas = runtime.view().canvas();
        let scale = canvas.dip_scale() * canvas.dpi_scale();
        if let Some(i) = self
            .footprints
            .iter()
            .position(|t| t.id == id && t.token == token && t.scale.to_bits() == scale.to_bits())
        {
            let target = self.footprints.remove(i).unwrap();
            self.footprints.push_front(target);
            return;
        }
        let document = runtime.editor().document();
        let Ok(Some((area, mask))) =
            runeshot_export::target_footprint_in(document, id, scale, runtime.canvas_bounds())
        else {
            return;
        };
        let Ok(mask) = mask.into_quarter_turns(document.quarter_turns()) else {
            return;
        };
        let (width, height) = (mask.width(), mask.height());
        let pixels = Pixels::new();
        pixels.set(width, height, highlight_pixels(mask));
        self.footprints.truncate(3);
        self.footprints.push_front(Target {
            id,
            token,
            scale,
            area,
            pixels,
        });
    }
}

// The white outside edge remains visible on red artwork. The red fill follows the
// selected object's glyphs, dashes and brush holes, even over an identically colored mark.
fn highlight_pixels(mask: PixelSurface) -> Vec<u8> {
    let w = mask.width() as usize;
    let h = mask.height() as usize;
    let alpha: Vec<_> = mask
        .bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[3])
        .collect();
    let mut pixels = mask.into_bytes();
    let peak = u16::from(*alpha.iter().max().unwrap_or(&0)).max(1);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let center = u16::from(alpha[i]);
            let edge = alpha[y * w + x.saturating_sub(1)]
                .max(alpha[y * w + (x + 1).min(w - 1)])
                .max(alpha[y.saturating_sub(1) * w + x])
                .max(alpha[(y + 1).min(h - 1) * w + x]);
            let color = if center == 0 {
                [
                    255,
                    255,
                    255,
                    u8::try_from(u16::from(edge) * 220 / peak).expect("edge alpha is at most 220"),
                ]
            } else {
                [
                    255,
                    40,
                    52,
                    u8::try_from(center * 205 / peak).expect("fill alpha is at most 205"),
                ]
            };
            pixels[i * 4..i * 4 + 4].copy_from_slice(&color);
        }
    }
    pixels
}

impl State {
    pub(crate) fn update_eraser_hover(&mut self, viewport: DipPoint, ctrl: bool) -> bool {
        self.ink.eraser.ctrl = ctrl;
        let active = self.active_editor_tool() == EditorTool::Eraser
            && !self.canvas_space_pan_held
            && self.canvas_pan_drag.is_none();
        let pointer = self
            .document_runtime
            .as_ref()
            .filter(|_| active)
            .and_then(|r| {
                let canvas = r.view().canvas();
                let p = canvas.viewport_to_document(viewport);
                (canvas.viewport().contains_point(viewport) && r.canvas_bounds().contains_point(p))
                    .then_some((p, r))
            });
        let eraser = &mut self.ink.eraser;
        let old = (eraser.mode, eraser.target);
        let Some((point, runtime)) = pointer else {
            eraser.clear();
            return old != (None, None);
        };
        let object_mode = self
            .ink
            .draft
            .as_ref()
            .map_or(ctrl, |d| matches!(d.kind, Gesture::EraseObject { .. }));
        let canvas = runtime.view().canvas();
        eraser.position.set([
            ui_scalar(viewport.x() - canvas.viewport().left()),
            ui_scalar(viewport.y() - canvas.viewport().top()),
        ]);
        eraser.mode = Some(object_mode);
        eraser.target = if let Some(Gesture::EraseObject {
            hits,
            publish_full_frame: true,
        }) = self.ink.draft.as_ref().map(|d| &d.kind)
        {
            hits.first().copied()
        } else if object_mode && self.ink.draft.is_none() {
            eraser.index(runtime).pick_in(
                runtime.editor().document(),
                point,
                NODE_HIT_TOLERANCE_DIPS / canvas.dip_scale(),
                runtime.canvas_bounds(),
            )
        } else {
            None
        };
        if let Some(id) = eraser.target {
            let scale = canvas.dip_scale() * canvas.dpi_scale();
            if eraser.footprints.front().is_none_or(|t| {
                t.id != id
                    || t.scale.to_bits() != scale.to_bits()
                    || t.token != runtime.operation_token()
            }) {
                eraser.remember_target(runtime, id);
                return true;
            }
        }
        old != (eraser.mode, eraser.target)
    }

    pub fn canvas_modifiers_changed(&mut self, mods: rune::Mods, tx: &mut Tx) {
        self.ink.eraser.ctrl = mods.ctrl;
        let sampler_changed = self.update_color_sampler_modifier(mods.ctrl);
        if sampler_changed
            || (self.active_editor_tool() == EditorTool::Eraser
                && self
                    .canvas_pointer_viewport
                    .is_some_and(|pointer| self.update_eraser_hover(pointer, mods.ctrl)))
        {
            tx.instant();
        } else {
            tx.live_only();
        }
    }

    pub(crate) fn refresh_eraser_hover(&mut self) {
        if let Some(pointer) = self.canvas_pointer_viewport {
            self.update_eraser_hover(pointer, self.ink.eraser.ctrl);
        }
    }

    pub(crate) fn eraser_cursor_appearance(&self) -> Option<(bool, f32)> {
        let eraser = &self.ink.eraser;
        let object_mode = eraser.mode?;
        if self.canvas_space_pan_held || self.canvas_pan_drag.is_some() {
            return None;
        }
        let canvas = self.document_runtime()?.view().canvas();
        let diameter = match self.ink.draft.as_ref().map(|d| &d.kind) {
            Some(Gesture::Brush { diameter, .. }) => *diameter,
            _ => self.eraser_diameter(),
        };
        let size =
            ui_scalar(diameter * canvas.dip_scale()).max(if object_mode { 12.0 } else { 2.0 });
        Some((object_mode, size))
    }

    pub(crate) fn eraser_cursor(&self) -> Option<El> {
        let (object_mode, size) = self.eraser_cursor_appearance()?;
        let eraser = &self.ink.eraser;
        let ring = if object_mode {
            tokens::annotation_color(runeshot_editor::Rgba::new(1.0, 0.14, 0.18, 1.0).unwrap())
        } else {
            Color::WHITE
        };
        let inner = (size - 2.).max(0.);
        Some(
            el().key(if object_mode {
                "eraser-object-cursor"
            } else {
                "eraser-brush-cursor"
            })
            .absolute(-size * 0.5, -size * 0.5)
            .size(size, size)
            .min_w(size)
            .min_h(size)
            .live_offset(&eraser.position)
            .radius(size * 0.5)
            .border(1., Color::BLACK)
            .child(
                el().absolute(1., 1.)
                    .size(inner, inner)
                    .radius(inner * 0.5)
                    .border(if object_mode { 2.0 } else { 1.0 }, ring)
                    .a11y_hidden(),
            )
            .instant_changes()
            .a11y_hidden(),
        )
    }

    pub(super) fn eraser_target_overlay(&self, origin: [f32; 2], scale: f32) -> Option<El> {
        let runtime = self.document_runtime()?;
        let hover = &self.ink.eraser;
        let id = hover.target?;
        let target = hover
            .footprints
            .front()
            .filter(|t| t.id == id && t.token == runtime.operation_token())?;
        let [x, y, w, h] = screen_rect(runtime.view().canvas(), target.area);
        Some(
            el().key("eraser-target")
                .absolute((x - origin[0]) / scale, (y - origin[1]) / scale)
                .size(w / scale, h / scale)
                .min_w(w / scale)
                .min_h(h / scale)
                .pixels_fit(&target.pixels, SurfaceFit::Fill)
                .a11y_hidden()
                .instant_changes(),
        )
    }
}
