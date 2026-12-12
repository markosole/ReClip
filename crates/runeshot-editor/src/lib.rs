//! Non-destructive screenshot document and editing engine.

#![forbid(unsafe_code)]

mod arrow;
mod canvas_transform;
mod command;
mod eraser;
mod history;
mod model;
mod objects;
mod rectangle;
mod stroke;

pub use arrow::{ArrowGeometry, ArrowMarker};
pub use canvas_transform::{
    CanvasTransform, CanvasTransformError, CanvasZoom, DipDelta, MAX_MANUAL_ZOOM, MIN_MANUAL_ZOOM,
    ScrollBounds, wheel_zoom_factor,
};
pub use command::{EditCommand, EditError, HistoryMerge, NodeLocation, PlacedNode};
pub use eraser::brush::{BrushEraseDraft, BrushMask};
pub use eraser::index::EraserPickIndex;
pub use history::{Editor, HistoryLimits, HistoryRevision, HistoryStats};
pub use model::{
    ArrowHead, ArrowNode, Background, BlendMode, BlurNode, CURRENT_SCHEMA_VERSION, ColorProfile,
    CornerRadiusPlacement, Document, DocumentError, EffectRegion, FillStyle, GroupNode, LineCap,
    LineJoin, LineNode, Node, NodeId, NodeKind, NodeMeta, Opacity, PixelateNode, Rgba,
    SecureRedactionNode, ShapeNode, StepBadgeNode, StrokeNode, StrokePattern, StrokeStyle,
    TextAlign, TextLayout, TextNode, TextStyle, Transform2D,
};
pub use objects::{Arrange, StackMove};
pub use rectangle::RoundedRectangleBorder;
pub use stroke::{StrokeError, StrokeSample, simplify_samples, smooth_samples};
