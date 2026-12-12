//! Deterministic flattening and image export boundaries.

#![forbid(unsafe_code)]

mod flatten;
mod jpeg_export;
mod png_export;
mod sink;
mod surface;
pub use flatten::{
    DARK_CANVAS_FILL, InkCoverage, LIGHT_CANVAS_FILL, LiveInkTile, TextBoxMetrics,
    annotation_bounds, canvas_bounds, canvas_can_expand, canvas_margins, flatten_canvas,
    include_canvas_bounds, measure_text, target_footprint, target_footprint_in, text_box_metrics,
};

pub use flatten::{
    AnnotationPaths, AnnotationStroke, FlattenError, FlattenOutput, RenderNotice, annotation_paths,
    flatten_document, flatten_region_excluding, flatten_region_with_brush, paint_stroke,
    update_brush_tile,
};
pub use jpeg_export::{JpegError, encode_jpeg};
pub use png_export::{
    Dpi, PngCompression, PngError, PngOptions, encode_png, encode_png_with_compression, write_png,
};
pub use sink::{AtomicWritePaths, SinkPathError};
pub use surface::{
    BlitMode, PixelFormat, PixelRect, PixelSurface, Rgb8, Rgba8, SurfaceError, SurfacePlacement,
    VirtualBounds, compose_surfaces,
};
pub use tiny_skia::PathSegment as AnnotationPathSegment;
