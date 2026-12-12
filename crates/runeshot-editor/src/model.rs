//! Versioned non-destructive document and scene graph.

use std::collections::HashSet;
use std::sync::Arc;

use runeshot_domain::{DocumentPoint, DocumentRect, DocumentSize, GeometryError};
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::stroke::{StrokeSample, point_segment_distance_squared};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(Uuid);

impl NodeId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub const fn from_uuid(value: Uuid) -> Self {
        Self(value)
    }

    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for NodeId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum ColorProfile {
    Srgb,
    DisplayP3,
    LinearExtendedSrgb,
    Unknown,
}

/// Immutable descriptor for the source pixels. Pixels live in the render/capture layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Background {
    asset_id: String,
    pixel_size: DocumentSize,
    color_profile: ColorProfile,
}

impl Background {
    pub fn new(
        asset_id: impl Into<String>,
        pixel_size: DocumentSize,
        color_profile: ColorProfile,
    ) -> Result<Self, DocumentError> {
        let value = Self {
            asset_id: asset_id.into(),
            pixel_size,
            color_profile,
        };
        value.validate()?;
        Ok(value)
    }

    pub fn asset_id(&self) -> &str {
        &self.asset_id
    }

    pub const fn pixel_size(&self) -> DocumentSize {
        self.pixel_size
    }

    pub const fn color_profile(&self) -> ColorProfile {
        self.color_profile
    }

    fn validate(&self) -> Result<(), DocumentError> {
        if self.asset_id.trim().is_empty() {
            return Err(DocumentError::EmptyBackgroundAsset);
        }
        if self.pixel_size.is_empty() {
            return Err(DocumentError::EmptyBackground);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Rgba {
    red: f32,
    green: f32,
    blue: f32,
    alpha: f32,
}

impl Rgba {
    pub fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Result<Self, DocumentError> {
        let value = Self {
            red,
            green,
            blue,
            alpha,
        };
        value.validate()?;
        Ok(value)
    }

    pub const fn red(self) -> f32 {
        self.red
    }

    pub const fn green(self) -> f32 {
        self.green
    }

    pub const fn blue(self) -> f32 {
        self.blue
    }

    pub const fn alpha(self) -> f32 {
        self.alpha
    }

    fn validate(self) -> Result<(), DocumentError> {
        if [self.red, self.green, self.blue, self.alpha]
            .into_iter()
            .all(|component| component.is_finite() && (0.0..=1.0).contains(&component))
        {
            Ok(())
        } else {
            Err(DocumentError::InvalidColor)
        }
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = RgbaWire::deserialize(deserializer)?;
        Self::new(wire.red, wire.green, wire.blue, wire.alpha).map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
struct RgbaWire {
    red: f32,
    green: f32,
    blue: f32,
    alpha: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Opacity(f32);

impl Opacity {
    pub fn new(value: f32) -> Result<Self, DocumentError> {
        if value.is_finite() && (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(DocumentError::InvalidOpacity)
        }
    }

    pub const fn get(self) -> f32 {
        self.0
    }
}

impl Default for Opacity {
    fn default() -> Self {
        Self(1.0)
    }
}

impl<'de> Deserialize<'de> for Opacity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(f32::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform2D {
    pub m11: f64,
    pub m12: f64,
    pub m21: f64,
    pub m22: f64,
    pub dx: f64,
    pub dy: f64,
}

impl Transform2D {
    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        dx: 0.0,
        dy: 0.0,
    };

    pub fn new(
        m11: f64,
        m12: f64,
        m21: f64,
        m22: f64,
        dx: f64,
        dy: f64,
    ) -> Result<Self, DocumentError> {
        let value = Self {
            m11,
            m12,
            m21,
            m22,
            dx,
            dy,
        };
        value.validate()?;
        Ok(value)
    }

    pub fn translation(dx: f64, dy: f64) -> Result<Self, DocumentError> {
        Self::new(1.0, 0.0, 0.0, 1.0, dx, dy)
    }

    pub fn apply(self, point: DocumentPoint) -> DocumentPoint {
        self.apply_checked(point)
            .expect("a validated transform maps finite geometry to finite geometry")
    }

    pub(crate) fn apply_checked(
        self,
        point: DocumentPoint,
    ) -> Result<DocumentPoint, DocumentError> {
        DocumentPoint::new(
            self.m11 * point.x() + self.m21 * point.y() + self.dx,
            self.m12 * point.x() + self.m22 * point.y() + self.dy,
        )
        .map_err(|_| DocumentError::InvalidTransform)
    }

    /// Returns a transform that applies `self` first and `after` second.
    #[must_use]
    pub fn then(self, after: Self) -> Self {
        Self {
            m11: after.m11 * self.m11 + after.m21 * self.m12,
            m12: after.m12 * self.m11 + after.m22 * self.m12,
            m21: after.m11 * self.m21 + after.m21 * self.m22,
            m22: after.m12 * self.m21 + after.m22 * self.m22,
            dx: after.m11 * self.dx + after.m21 * self.dy + after.dx,
            dy: after.m12 * self.dx + after.m22 * self.dy + after.dy,
        }
    }

    pub fn inverse(self) -> Option<Self> {
        let determinant = self.m11 * self.m22 - self.m21 * self.m12;
        if !determinant.is_finite() || determinant.abs() <= 1.0e-12 {
            return None;
        }
        let m11 = self.m22 / determinant;
        let m12 = -self.m12 / determinant;
        let m21 = -self.m21 / determinant;
        let m22 = self.m11 / determinant;
        let dx = -(m11 * self.dx + m21 * self.dy);
        let dy = -(m12 * self.dx + m22 * self.dy);
        Some(Self {
            m11,
            m12,
            m21,
            m22,
            dx,
            dy,
        })
    }

    pub fn map_rect(self, rect: DocumentRect) -> DocumentRect {
        let points = [
            DocumentPoint::new(rect.left(), rect.top()).expect("rect edges are finite"),
            DocumentPoint::new(rect.right(), rect.top()).expect("rect edges are finite"),
            DocumentPoint::new(rect.right(), rect.bottom()).expect("rect edges are finite"),
            DocumentPoint::new(rect.left(), rect.bottom()).expect("rect edges are finite"),
        ]
        .map(|point| self.apply(point));
        bounds_for_points(points, 0.0).expect("four corners have bounds")
    }

    fn validate(self) -> Result<(), DocumentError> {
        let values = [self.m11, self.m12, self.m21, self.m22, self.dx, self.dy];
        if !values.into_iter().all(f64::is_finite) || self.inverse().is_none() {
            return Err(DocumentError::InvalidTransform);
        }
        Ok(())
    }
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeMeta {
    pub transform: Transform2D,
    pub opacity: Opacity,
    pub blend_mode: BlendMode,
    pub visible: bool,
    pub locked: bool,
    pub accessibility_label: Option<String>,
}

impl Default for NodeMeta {
    fn default() -> Self {
        Self {
            transform: Transform2D::IDENTITY,
            opacity: Opacity::default(),
            blend_mode: BlendMode::Normal,
            visible: true,
            locked: false,
            accessibility_label: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum LineCap {
    Butt,
    Square,
    #[default]
    Round,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum LineJoin {
    Miter,
    Bevel,
    #[default]
    Round,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum StrokePattern {
    #[default]
    Solid,
    Dash,
    Dot,
}

impl StrokePattern {
    pub fn intervals(self, width: f64) -> Option<(f64, f64)> {
        match self {
            Self::Solid => None,
            Self::Dash => Some((3.0 * width, 2.0 * width)),
            Self::Dot => Some((0.01 * width, 2.0 * width)),
        }
    }

    /// Painted intervals within a segment, in local pixels from its start. Offset is the
    /// distance already traversed around the contour and keeps the phase continuous at a join.
    pub fn painted_spans(
        self,
        width: f64,
        offset: f64,
        length: f64,
    ) -> impl Iterator<Item = (f64, f64)> {
        let intervals = self.intervals(width);
        let mut cursor = intervals.map_or(0.0, |(on, off)| -offset.rem_euclid(on + off));
        std::iter::from_fn(move || {
            if !cursor.is_finite() || !length.is_finite() || cursor >= length || width <= 0.0 {
                return None;
            }
            let Some((on, off)) = intervals else {
                cursor = length;
                return Some((0.0, length));
            };
            if cursor + on <= 0.0 {
                cursor += on + off;
            }
            if cursor >= length {
                return None;
            }
            let span = (cursor.max(0.0), (cursor + on).min(length));
            let next = cursor + on + off;
            cursor = if next > cursor { next } else { length };
            Some(span)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub color: Rgba,
    pub width: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    #[serde(default)]
    pub pattern: StrokePattern,
}

impl StrokeStyle {
    pub fn new(color: Rgba, width: f64) -> Result<Self, DocumentError> {
        let value = Self {
            color,
            width,
            cap: LineCap::Round,
            join: LineJoin::Round,
            pattern: StrokePattern::Solid,
        };
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), DocumentError> {
        self.color.validate()?;
        if !self.width.is_finite() || self.width <= 0.0 {
            return Err(DocumentError::InvalidStrokeWidth);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FillStyle {
    pub fill: Option<Rgba>,
    pub stroke: Option<StrokeStyle>,
    pub corner_radius: f64,
    #[serde(default)]
    pub corner_radius_placement: CornerRadiusPlacement,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CornerRadiusPlacement {
    #[default]
    Both,
    Outside,
    Inside,
}

impl FillStyle {
    fn validate(&self) -> Result<(), DocumentError> {
        if let Some(fill) = self.fill {
            fill.validate()?;
        }
        if let Some(stroke) = &self.stroke {
            stroke.validate()?;
        }
        if !self.corner_radius.is_finite() || self.corner_radius < 0.0 {
            return Err(DocumentError::InvalidNodeValue("corner radius"));
        }
        if self.fill.is_none() && self.stroke.is_none() {
            return Err(DocumentError::InvalidNodeValue("empty shape style"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub font_family: String,
    pub font_size: f64,
    pub color: Rgba,
    pub bold: bool,
    pub italic: bool,
    pub align: TextAlign,
    #[serde(default = "default_line_height")]
    pub line_height: f64,
}

const fn default_line_height() -> f64 {
    1.2
}

impl TextStyle {
    fn validate(&self) -> Result<(), DocumentError> {
        if self.font_family.trim().is_empty() {
            return Err(DocumentError::InvalidNodeValue("font family"));
        }
        if !self.font_size.is_finite() || self.font_size <= 0.0 {
            return Err(DocumentError::InvalidNodeValue("font size"));
        }
        if !self.line_height.is_finite() || self.line_height <= 0.0 {
            return Err(DocumentError::InvalidNodeValue("line height"));
        }
        self.color.validate()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeNode {
    pub samples: Vec<StrokeSample>,
    pub style: StrokeStyle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineNode {
    pub start: DocumentPoint,
    pub end: DocumentPoint,
    pub style: StrokeStyle,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum ArrowHead {
    None,
    #[default]
    Triangle,
    Open,
    Circle,
    Diamond,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArrowNode {
    pub line: LineNode,
    pub start_head: ArrowHead,
    pub end_head: ArrowHead,
    pub head_size: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeNode {
    pub bounds: DocumentRect,
    pub style: FillStyle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextNode {
    pub bounds: DocumentRect,
    pub text: String,
    pub style: TextStyle,
    #[serde(default)]
    pub auto_width: bool,
    #[serde(default)]
    pub layout: TextLayout,
}

/// Distinguishes existing text placement from text fitted by the box editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextLayout {
    #[default]
    Legacy,
    Fitted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectRegion {
    pub bounds: DocumentRect,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlurNode {
    pub region: EffectRegion,
    pub radius: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PixelateNode {
    pub region: EffectRegion,
    pub block_size: f64,
}

/// An export-enforced destructive replacement. Unlike blur/pixelation, flattened output must
/// replace every covered source pixel with `fill` and must not retain recoverable metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SecureRedactionNode {
    pub region: EffectRegion,
    pub fill: Rgba,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepBadgeNode {
    pub center: DocumentPoint,
    pub radius: f64,
    pub number: u32,
    pub fill: Rgba,
    pub text_color: Rgba,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupNode {
    pub(crate) children: Vec<Node>,
}

impl GroupNode {
    pub fn new(children: Vec<Node>) -> Result<Self, DocumentError> {
        if children.is_empty() {
            return Err(DocumentError::EmptyGroup);
        }
        Ok(Self { children })
    }

    pub fn children(&self) -> &[Node] {
        &self.children
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum NodeKind {
    Stroke(StrokeNode),
    Highlight(StrokeNode),
    Line(LineNode),
    Arrow(ArrowNode),
    Rectangle(ShapeNode),
    Ellipse(ShapeNode),
    Text(TextNode),
    Blur(BlurNode),
    Pixelate(PixelateNode),
    SecureRedaction(SecureRedactionNode),
    StepBadge(StepBadgeNode),
    Group(GroupNode),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    id: NodeId,
    meta: NodeMeta,
    kind: Arc<NodeKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) erasures: Arc<Vec<crate::BrushMask>>,
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.meta == other.meta
            && (Arc::ptr_eq(&self.kind, &other.kind) || self.kind == other.kind)
            && (Arc::ptr_eq(&self.erasures, &other.erasures) || self.erasures == other.erasures)
    }
}

impl Node {
    pub fn new(id: NodeId, kind: NodeKind) -> Self {
        Self {
            id,
            meta: NodeMeta::default(),
            kind: Arc::new(kind),
            erasures: Arc::default(),
        }
    }

    pub const fn id(&self) -> NodeId {
        self.id
    }

    pub const fn meta(&self) -> &NodeMeta {
        &self.meta
    }

    pub fn meta_mut(&mut self) -> &mut NodeMeta {
        &mut self.meta
    }

    pub fn kind(&self) -> &NodeKind {
        &self.kind
    }

    pub fn erasures(&self) -> &[crate::BrushMask] {
        &self.erasures
    }

    pub fn kind_mut(&mut self) -> &mut NodeKind {
        Arc::make_mut(&mut self.kind)
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        let payload = match self.kind() {
            NodeKind::Stroke(mark) | NodeKind::Highlight(mark) => {
                mark.samples.capacity() * size_of::<StrokeSample>()
            }
            NodeKind::Text(text) => text.text.capacity() + text.style.font_family.capacity(),
            NodeKind::Group(group) => node_list_bytes(&group.children),
            _ => 0,
        };
        let mask_bytes: usize = self
            .erasures
            .iter()
            .map(|mask| mask.segments.capacity() * size_of::<[DocumentPoint; 2]>())
            .sum();
        size_of::<NodeKind>()
            + self
                .meta
                .accessibility_label
                .as_ref()
                .map_or(0, String::capacity)
            + payload
            + self.erasures.capacity() * size_of::<crate::BrushMask>()
            + mask_bytes
    }

    pub fn local_bounds(&self) -> Result<DocumentRect, DocumentError> {
        local_bounds(&self.kind)
    }

    pub(crate) fn validate(&self, seen: &mut HashSet<NodeId>) -> Result<(), DocumentError> {
        if !seen.insert(self.id) {
            return Err(DocumentError::DuplicateNodeId(self.id));
        }
        self.meta.transform.validate()?;
        if !self.erasures.is_empty() && !crate::eraser::brush::accepts_brush(&self.kind) {
            return Err(DocumentError::InvalidNodeValue(
                "this node cannot carry a brush mask",
            ));
        }
        for mask in self.erasures.iter() {
            mask.validate()?;
        }
        validate_kind(&self.kind, seen).map_err(|error| DocumentError::InvalidNode {
            id: self.id,
            reason: error.to_string(),
        })
    }
}

fn node_list_bytes(nodes: &Vec<Node>) -> usize {
    nodes.capacity() * size_of::<Node>() + nodes.iter().map(Node::heap_bytes).sum::<usize>()
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Document {
    schema_version: u32,
    background: Background,
    canvas_size: DocumentSize,
    crop: DocumentRect,
    quarter_turns: u8,
    pub(crate) nodes: Arc<Vec<Node>>,
}

impl Document {
    pub fn new(background: Background, canvas_size: DocumentSize) -> Result<Self, DocumentError> {
        if canvas_size.is_empty() {
            return Err(DocumentError::EmptyCanvas);
        }
        let crop = DocumentRect::from_xywh(0.0, 0.0, canvas_size.width(), canvas_size.height())?;
        let document = Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            background,
            canvas_size,
            crop,
            quarter_turns: 0,
            nodes: Arc::default(),
        };
        document.validate()?;
        Ok(document)
    }

    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub const fn background(&self) -> &Background {
        &self.background
    }

    pub const fn canvas_size(&self) -> DocumentSize {
        self.canvas_size
    }

    pub const fn crop(&self) -> DocumentRect {
        self.crop
    }

    /// Clockwise quarter turns applied to the flattened, cropped image.
    pub const fn quarter_turns(&self) -> u8 {
        self.quarter_turns
    }

    pub(crate) fn set_quarter_turns_unchecked(&mut self, turns: u8) {
        self.quarter_turns = turns;
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Estimates allocations retained by this immutable scene, excluding source pixels.
    /// Counts vector capacities without walking freehand samples. Treat shared objects as
    /// independently owned so snapshots can safely be charged to a staging memory budget.
    pub fn retained_semantic_bytes(&self) -> usize {
        size_of::<Self>() + self.background.asset_id.capacity() + node_list_bytes(&self.nodes)
    }

    pub(crate) fn nodes_mut(&mut self) -> &mut Vec<Node> {
        Arc::make_mut(&mut self.nodes)
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        find_node(&self.nodes, id)
    }

    pub fn world_bounds(&self, id: NodeId) -> Result<DocumentRect, DocumentError> {
        world_bounds_for_id(&self.nodes, id, Transform2D::IDENTITY)
            .ok_or(DocumentError::NodeNotFound(id))?
    }

    pub fn hit_test(&self, point: DocumentPoint, tolerance: f64) -> Option<NodeId> {
        if !tolerance.is_finite() || tolerance < 0.0 {
            return None;
        }
        hit_nodes(&self.nodes, point, tolerance, Transform2D::IDENTITY)
    }

    pub fn validate(&self) -> Result<(), DocumentError> {
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(DocumentError::UnsupportedSchema(self.schema_version));
        }
        self.background.validate()?;
        if self.canvas_size.is_empty() {
            return Err(DocumentError::EmptyCanvas);
        }
        let canvas = DocumentRect::from_xywh(
            0.0,
            0.0,
            self.canvas_size.width(),
            self.canvas_size.height(),
        )?;
        if self.crop.is_empty() || !canvas.contains_rect(self.crop) {
            return Err(DocumentError::InvalidCrop);
        }
        if self.quarter_turns > 3 {
            return Err(DocumentError::InvalidOrientation);
        }
        let mut seen = HashSet::new();
        for node in self.nodes.iter() {
            node.validate(&mut seen)?;
        }
        Ok(())
    }

    pub(crate) fn set_crop_unchecked(&mut self, crop: DocumentRect) {
        self.crop = crop;
    }
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = DocumentWire::deserialize(deserializer)?;
        let document = Self {
            schema_version: wire.schema_version,
            background: wire.background,
            canvas_size: wire.canvas_size,
            crop: wire.crop,
            quarter_turns: wire.quarter_turns,
            nodes: wire.nodes.into(),
        };
        document.validate().map_err(serde::de::Error::custom)?;
        Ok(document)
    }
}

#[derive(Deserialize)]
struct DocumentWire {
    schema_version: u32,
    background: Background,
    canvas_size: DocumentSize,
    crop: DocumentRect,
    #[serde(default)]
    quarter_turns: u8,
    nodes: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum DocumentError {
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error("unsupported document schema version {0}")]
    UnsupportedSchema(u32),
    #[error("background asset id cannot be empty")]
    EmptyBackgroundAsset,
    #[error("background dimensions must have positive area")]
    EmptyBackground,
    #[error("canvas dimensions must have positive area")]
    EmptyCanvas,
    #[error("crop must have positive area and remain inside the canvas")]
    InvalidCrop,
    #[error("document orientation must be zero to three clockwise quarter turns")]
    InvalidOrientation,
    #[error("RGBA components must be finite and between zero and one")]
    InvalidColor,
    #[error("opacity must be finite and between zero and one")]
    InvalidOpacity,
    #[error("transform must be finite and invertible")]
    InvalidTransform,
    #[error("stroke width must be finite and greater than zero")]
    InvalidStrokeWidth,
    #[error("invalid node value: {0}")]
    InvalidNodeValue(&'static str),
    #[error("group must contain at least one node")]
    EmptyGroup,
    #[error("node id {0:?} appears more than once")]
    DuplicateNodeId(NodeId),
    #[error("node {id:?} is invalid: {reason}")]
    InvalidNode { id: NodeId, reason: String },
    #[error("node {0:?} was not found")]
    NodeNotFound(NodeId),
}

fn validate_kind(kind: &NodeKind, seen: &mut HashSet<NodeId>) -> Result<(), DocumentError> {
    match kind {
        NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => {
            if stroke.samples.is_empty() {
                return Err(DocumentError::InvalidNodeValue("empty stroke"));
            }
            stroke.style.validate()?;
        }
        NodeKind::Line(line) => line.style.validate()?,
        NodeKind::Arrow(arrow) => {
            arrow.line.style.validate()?;
            positive_finite(arrow.head_size, "arrow head size")?;
        }
        NodeKind::Rectangle(shape) | NodeKind::Ellipse(shape) => {
            positive_rect(shape.bounds, "shape bounds")?;
            shape.style.validate()?;
        }
        NodeKind::Text(text) => {
            positive_rect(text.bounds, "text bounds")?;
            if text.text.is_empty() {
                return Err(DocumentError::InvalidNodeValue("empty text"));
            }
            text.style.validate()?;
        }
        NodeKind::Blur(blur) => {
            positive_rect(blur.region.bounds, "blur bounds")?;
            positive_finite(blur.radius, "blur radius")?;
        }
        NodeKind::Pixelate(pixelate) => {
            positive_rect(pixelate.region.bounds, "pixelate bounds")?;
            positive_finite(pixelate.block_size, "pixel block size")?;
        }
        NodeKind::SecureRedaction(redaction) => {
            positive_rect(redaction.region.bounds, "redaction bounds")?;
            redaction.fill.validate()?;
            if redaction.fill.alpha() < 1.0 {
                return Err(DocumentError::InvalidNodeValue(
                    "secure redaction fill must be opaque",
                ));
            }
        }
        NodeKind::StepBadge(step) => {
            positive_finite(step.radius, "step radius")?;
            if step.number == 0 {
                return Err(DocumentError::InvalidNodeValue("step number"));
            }
            step.fill.validate()?;
            step.text_color.validate()?;
        }
        NodeKind::Group(group) => {
            if group.children.is_empty() {
                return Err(DocumentError::EmptyGroup);
            }
            for child in &group.children {
                child.validate(seen)?;
            }
        }
    }
    Ok(())
}

fn positive_rect(rect: DocumentRect, name: &'static str) -> Result<(), DocumentError> {
    if rect.is_empty() {
        Err(DocumentError::InvalidNodeValue(name))
    } else {
        Ok(())
    }
}

fn positive_finite(value: f64, name: &'static str) -> Result<(), DocumentError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(DocumentError::InvalidNodeValue(name))
    }
}

fn local_bounds(kind: &NodeKind) -> Result<DocumentRect, DocumentError> {
    match kind {
        NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => bounds_for_points(
            stroke.samples.iter().map(|sample| sample.position()),
            stroke.style.width / 2.0,
        )
        .ok_or(DocumentError::InvalidNodeValue("empty stroke")),
        NodeKind::Line(line) => bounds_for_points([line.start, line.end], line.style.width / 2.0)
            .ok_or(DocumentError::InvalidNodeValue("line bounds")),
        NodeKind::Arrow(arrow) => arrow.local_bounds(),
        NodeKind::Rectangle(shape) | NodeKind::Ellipse(shape) => Ok(shape.bounds),
        NodeKind::Text(text) => Ok(text.bounds),
        NodeKind::Blur(blur) => Ok(blur.region.bounds),
        NodeKind::Pixelate(pixelate) => Ok(pixelate.region.bounds),
        NodeKind::SecureRedaction(redaction) => Ok(redaction.region.bounds),
        NodeKind::StepBadge(step) => DocumentRect::from_xywh(
            step.center.x() - step.radius,
            step.center.y() - step.radius,
            step.radius * 2.0,
            step.radius * 2.0,
        )
        .map_err(DocumentError::from),
        NodeKind::Group(group) => union_bounds(
            group
                .children
                .iter()
                .map(|child| world_bounds_node(child, Transform2D::IDENTITY))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter(),
        )
        .ok_or(DocumentError::EmptyGroup),
    }
}

pub(crate) fn bounds_for_points(
    points: impl IntoIterator<Item = DocumentPoint>,
    padding: f64,
) -> Option<DocumentRect> {
    let mut points = points.into_iter();
    let first = points.next()?;
    let mut left = first.x();
    let mut top = first.y();
    let mut right = first.x();
    let mut bottom = first.y();
    for point in points {
        left = left.min(point.x());
        top = top.min(point.y());
        right = right.max(point.x());
        bottom = bottom.max(point.y());
    }
    DocumentRect::from_edges(
        left - padding,
        top - padding,
        right + padding,
        bottom + padding,
    )
    .ok()
}

pub(crate) fn union_bounds(mut bounds: impl Iterator<Item = DocumentRect>) -> Option<DocumentRect> {
    let first = bounds.next()?;
    let (mut left, mut top, mut right, mut bottom) =
        (first.left(), first.top(), first.right(), first.bottom());
    for bounds in bounds {
        left = left.min(bounds.left());
        top = top.min(bounds.top());
        right = right.max(bounds.right());
        bottom = bottom.max(bounds.bottom());
    }
    DocumentRect::from_edges(left, top, right, bottom).ok()
}

fn find_node(nodes: &[Node], id: NodeId) -> Option<&Node> {
    for node in nodes {
        if node.id == id {
            return Some(node);
        }
        if let NodeKind::Group(group) = node.kind()
            && let Some(found) = find_node(&group.children, id)
        {
            return Some(found);
        }
    }
    None
}

fn world_bounds_for_id(
    nodes: &[Node],
    id: NodeId,
    parent: Transform2D,
) -> Option<Result<DocumentRect, DocumentError>> {
    for node in nodes {
        let world = node.meta.transform.then(parent);
        if node.id == id {
            return Some(world_bounds_node(node, parent));
        }
        if let NodeKind::Group(group) = node.kind()
            && let Some(bounds) = world_bounds_for_id(&group.children, id, world)
        {
            return Some(bounds);
        }
    }
    None
}

pub(crate) fn world_bounds_node(
    node: &Node,
    parent: Transform2D,
) -> Result<DocumentRect, DocumentError> {
    let world = node.meta.transform.then(parent);
    match node.kind() {
        NodeKind::Group(group) => union_bounds(
            group
                .children
                .iter()
                .map(|child| world_bounds_node(child, world))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter(),
        )
        .ok_or(DocumentError::EmptyGroup),
        NodeKind::Line(line) => bounds_for_points(
            [
                world.apply_checked(line.start)?,
                world.apply_checked(line.end)?,
            ],
            line.style.width / 2.0,
        )
        .ok_or(DocumentError::InvalidNodeValue("line bounds")),
        NodeKind::Arrow(arrow) => arrow.map_endpoints(world)?.local_bounds(),
        _ => Ok(world.map_rect(node.local_bounds()?)),
    }
}

fn hit_nodes(
    nodes: &[Node],
    point: DocumentPoint,
    tolerance: f64,
    parent: Transform2D,
) -> Option<NodeId> {
    for node in nodes.iter().rev() {
        if !node.meta.visible || node.meta.locked {
            continue;
        }
        let world = node.meta.transform.then(parent);
        if let NodeKind::Group(group) = node.kind() {
            if let Some(hit) = hit_nodes(&group.children, point, tolerance, world) {
                return Some(hit);
            }
            continue;
        }
        if hit_kind(&node.kind, world, point, tolerance)
            && !crate::eraser::brush::point_erased(node, world, point, tolerance)
        {
            return Some(node.id);
        }
    }
    None
}

fn hit_kind(
    kind: &NodeKind,
    world: Transform2D,
    document_point: DocumentPoint,
    tolerance: f64,
) -> bool {
    let Some(inverse) = world.inverse() else {
        return false;
    };
    let point = inverse.apply(document_point);
    match kind {
        NodeKind::Stroke(stroke) | NodeKind::Highlight(stroke) => {
            hit_polyline(&stroke.samples, point, tolerance + stroke.style.width / 2.0)
        }
        NodeKind::Line(line) => {
            point_segment_distance_squared(
                document_point,
                world.apply(line.start),
                world.apply(line.end),
            ) <= (tolerance + line.style.width / 2.0).powi(2)
        }
        NodeKind::Arrow(_) => {
            crate::eraser::hit_painted_point(kind, world, document_point, tolerance)
        }
        NodeKind::Ellipse(shape) => {
            hit_ellipse(shape.bounds, point, 0.0)
                || crate::eraser::hit_painted_point(kind, world, document_point, tolerance)
        }
        NodeKind::Rectangle(shape) => {
            contains_with_tolerance(shape.bounds, point, 0.0)
                || crate::eraser::hit_painted_point(kind, world, document_point, tolerance)
        }
        NodeKind::Text(text) => contains_with_tolerance(text.bounds, point, tolerance),
        NodeKind::Blur(blur) => contains_with_tolerance(blur.region.bounds, point, tolerance),
        NodeKind::Pixelate(pixelate) => {
            contains_with_tolerance(pixelate.region.bounds, point, tolerance)
        }
        NodeKind::SecureRedaction(redaction) => {
            contains_with_tolerance(redaction.region.bounds, point, tolerance)
        }
        NodeKind::StepBadge(step) => {
            let dx = point.x() - step.center.x();
            let dy = point.y() - step.center.y();
            dx * dx + dy * dy <= (step.radius + tolerance).powi(2)
        }
        NodeKind::Group(_) => false,
    }
}

fn hit_polyline(samples: &[StrokeSample], point: DocumentPoint, distance: f64) -> bool {
    match samples {
        [] => false,
        [sample] => {
            let dx = point.x() - sample.position().x();
            let dy = point.y() - sample.position().y();
            dx * dx + dy * dy <= distance * distance
        }
        _ => samples.windows(2).any(|window| {
            point_segment_distance_squared(point, window[0].position(), window[1].position())
                <= distance * distance
        }),
    }
}

fn contains_with_tolerance(rect: DocumentRect, point: DocumentPoint, tolerance: f64) -> bool {
    point.x() >= rect.left() - tolerance
        && point.x() <= rect.right() + tolerance
        && point.y() >= rect.top() - tolerance
        && point.y() <= rect.bottom() + tolerance
}

fn hit_ellipse(rect: DocumentRect, point: DocumentPoint, tolerance: f64) -> bool {
    let radius_x = rect.size().width() / 2.0 + tolerance;
    let radius_y = rect.size().height() / 2.0 + tolerance;
    if radius_x <= 0.0 || radius_y <= 0.0 {
        return false;
    }
    let center = rect.center();
    let x = (point.x() - center.x()) / radius_x;
    let y = (point.y() - center.y()) / radius_y;
    x * x + y * y <= 1.0
}
