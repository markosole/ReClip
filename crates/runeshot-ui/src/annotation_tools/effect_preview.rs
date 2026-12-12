//! Latest-only raster work for annotation, crop, and object transform previews.
use super::*;
use runeshot_app::DocumentRenderSnapshot;
use runeshot_editor::{BlendMode, Transform2D};
use runeshot_export::{
    AnnotationPaths, PixelRect, PixelSurface, annotation_paths, canvas_bounds, canvas_can_expand,
    flatten_canvas, flatten_region_excluding, include_canvas_bounds,
};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex};

struct Request {
    snapshot: Arc<DocumentRenderSnapshot>,
    render: Render,
    pixels: Pixels,
}

enum Render {
    Region {
        node: Option<Node>,
        turns: u8,
        region: PixelRect,
    },
    Transform {
        command: EditCommand,
        ready: rune::Live<f32>,
    },
}

impl Request {
    fn render(&self) -> Option<PixelSurface> {
        let background = self.snapshot.background().surface();
        match &self.render {
            Render::Region {
                node,
                turns,
                region,
            } => {
                let mut doc = self.snapshot.document().clone();
                if let Some(node) = node {
                    EditCommand::Insert {
                        location: NodeLocation {
                            parent: None,
                            index: doc.nodes().len(),
                        },
                        node: node.clone(),
                    }
                    .apply(&mut doc)
                    .ok()?;
                }
                flatten_region_excluding(background, &doc, *region, &Default::default())
                    .ok()?
                    .into_quarter_turns(*turns)
                    .ok()
            }
            Render::Transform { command, .. } => {
                let mut doc = self.snapshot.document().clone();
                command.apply(&mut doc).ok()?;
                Some(flatten_canvas(background, &doc, None).ok()?.surface)
            }
        }
    }
}
#[derive(Default)]
struct Inbox {
    next: Option<Request>,
    closed: bool,
}
pub(super) struct Worker {
    inbox: Arc<(Mutex<Inbox>, Condvar)>,
}
impl fmt::Debug for Worker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Worker").finish_non_exhaustive()
    }
}
impl Worker {
    fn new() -> Option<Self> {
        let inbox = Arc::new((Mutex::new(Inbox::default()), Condvar::new()));
        let shared = Arc::clone(&inbox);
        std::thread::Builder::new()
            .name("annotation-preview".into())
            .spawn(move || {
                loop {
                    let (lock, ready) = &*shared;
                    let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while !queue.closed && queue.next.is_none() {
                        queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
                    }
                    if queue.closed {
                        return;
                    }
                    let Some(request) = queue.next.take() else {
                        continue;
                    };
                    drop(queue);
                    let Some(surface) = request.render() else {
                        continue;
                    };
                    request
                        .pixels
                        .set(surface.width(), surface.height(), surface.into_bytes());
                    if let Render::Transform { ready, .. } = request.render {
                        ready.set(1.0);
                    }
                }
            })
            .ok()?;
        Some(Self { inbox })
    }
    fn submit(&self, request: Request) {
        let (lock, ready) = &*self.inbox;
        lock.lock().unwrap_or_else(|e| e.into_inner()).next = Some(request);
        ready.notify_one();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let (lock, ready) = &*self.inbox;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.closed = true;
        q.next = None;
        ready.notify_one();
    }
}

pub(crate) struct TransformPreview {
    snapshot: Arc<DocumentRenderSnapshot>,
    pub(crate) pixels: Pixels,
    pub(crate) ready: rune::Live<f32>,
    pub(crate) raster_bounds: DocumentRect,
    requested: Option<EditCommand>,
    vector: Option<AnnotationPaths>,
}

impl fmt::Debug for TransformPreview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransformPreview")
            .field("pixels", &self.pixels)
            .finish_non_exhaustive()
    }
}

impl TransformPreview {
    pub(crate) fn new(runtime: &DocumentRuntime) -> Self {
        Self {
            snapshot: Arc::new(runtime.render_snapshot()),
            pixels: Pixels::new(),
            ready: rune::Live::new(0.0),
            raster_bounds: runtime.canvas_bounds(),
            requested: None,
            vector: None,
        }
    }

    pub(crate) fn vector_bounds(&self, bounds: DocumentRect) -> DocumentRect {
        if canvas_can_expand(self.snapshot.document())
            && let Some(paths) = &self.vector
            && let Ok(Some(painted)) = paths.bounds(Transform2D::IDENTITY)
            && let Ok(expanded) = include_canvas_bounds(bounds, painted)
        {
            return expanded;
        }
        bounds
    }

    pub(crate) fn vector_overlay(
        &self,
        canvas: &CanvasTransform,
        crop: DocumentRect,
    ) -> Option<El> {
        let paths = self.vector.as_ref()?;
        preview::vector_preview(canvas, paths, crop, Transform2D::IDENTITY)
            .map(|el| el.key("transform-preview-vector"))
    }
}

impl State {
    pub(crate) fn request_transform_preview(
        &mut self,
        preview: &mut TransformPreview,
        command: &EditCommand,
    ) {
        if preview.requested.as_ref() == Some(command) {
            return;
        }
        if self.annotations.worker.is_none() {
            self.annotations.worker = Worker::new();
        }
        if let Some(worker) = &self.annotations.worker {
            // An unmasked top layer can be painted directly by Rune over a stationary
            // background. Only the underlay needs CPU rasterization in that case.
            let nodes = preview.snapshot.document().nodes();
            if let EditCommand::Replace { id, before, after } = command
                && preview.raster_bounds == preview.snapshot.document().crop()
                && nodes.last().is_some_and(|node| node.id() == *id)
                && after.meta().blend_mode == BlendMode::Normal
                && after.erasures().is_empty()
                && let Ok(Some(paths)) = annotation_paths(after)
            {
                let needs_underlay = preview.vector.is_none();
                if needs_underlay && preview.requested.is_some() {
                    preview.ready = rune::Live::new(0.0);
                    preview.pixels = Pixels::new();
                }
                preview.vector = Some(paths);
                preview.requested = Some(command.clone());
                if needs_underlay {
                    worker.submit(Request {
                        snapshot: Arc::clone(&preview.snapshot),
                        render: Render::Transform {
                            command: EditCommand::Remove {
                                location: NodeLocation {
                                    parent: None,
                                    index: nodes.len() - 1,
                                },
                                node: before.clone(),
                            },
                            ready: preview.ready.clone(),
                        },
                        pixels: preview.pixels.clone(),
                    });
                }
                return;
            }
            let mut document = preview.snapshot.document().clone();
            if command.apply(&mut document).is_err() {
                return;
            }
            let bounds = canvas_bounds(&document).unwrap_or_else(|_| document.crop());
            if preview.vector.take().is_some() || preview.raster_bounds != bounds {
                // In-flight requests can still write their old handles.
                preview.ready = rune::Live::new(0.0);
                preview.pixels = Pixels::new();
                preview.raster_bounds = bounds;
            }
            worker.submit(Request {
                snapshot: Arc::clone(&preview.snapshot),
                render: Render::Transform {
                    command: command.clone(),
                    ready: preview.ready.clone(),
                },
                pixels: preview.pixels.clone(),
            });
            preview.requested = Some(command.clone());
        }
    }

    pub(crate) fn request_crop_preview(&mut self, turns: u8) {
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        let background = runtime.background().surface();
        let Ok(region) = PixelRect::new(0, 0, background.width(), background.height()) else {
            return;
        };
        let snapshot = Arc::new(runtime.render_snapshot());
        if self.annotations.worker.is_none() {
            self.annotations.worker = Worker::new();
        }
        let Some(worker) = self.annotations.worker.as_ref() else {
            return;
        };
        let pixels = Pixels::new();
        worker.submit(Request {
            snapshot,
            render: Render::Region {
                node: None,
                turns,
                region,
            },
            pixels: pixels.clone(),
        });
        self.annotations.rotated_preview = Some(pixels);
    }
    pub(super) fn preview_effect(&mut self) {
        let Some(d) = self.annotations.draft.as_ref() else {
            return;
        };
        if !matches!(d.tool, EditorTool::Blur | EditorTool::Pixelate) {
            return;
        }
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        let doc = runtime.editor().document();
        let Some(node) = d.node(doc.crop()) else {
            return;
        };
        let Some(bounds) = node
            .local_bounds()
            .ok()
            .and_then(|r| r.intersection(runtime.view().canvas().visible_document_rect()))
        else {
            return;
        };
        let x = bounds.left().floor().max(0.) as u32;
        let y = bounds.top().floor().max(0.) as u32;
        let w = bounds.right().ceil() as u32 - x;
        let h = bounds.bottom().ceil() as u32 - y;
        if w == 0 || h == 0 {
            return;
        }
        let Ok(region) = PixelRect::new(x, y, w, h) else {
            return;
        };
        let rect = DocumentRect::from_xywh(f64::from(x), f64::from(y), f64::from(w), f64::from(h))
            .expect("bounded tile");
        let Some(snapshot) = self.annotations.effect_snapshot.clone() else {
            return;
        };
        if self.annotations.worker.is_none() {
            self.annotations.worker = Worker::new();
        }
        let Some(worker) = self.annotations.worker.as_ref() else {
            return;
        };
        let pixels = Pixels::new();
        worker.submit(Request {
            render: Render::Region {
                turns: snapshot.document().quarter_turns(),
                node: Some(node),
                region,
            },
            snapshot,
            pixels: pixels.clone(),
        });
        self.annotations.effect_tile = Some((rect, pixels));
    }
}
