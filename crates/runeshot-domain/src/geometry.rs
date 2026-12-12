//! Strongly typed geometry and coordinate-space conversion.

use core::marker::PhantomData;

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

/// Marker trait implemented by coordinate-space unit types.
pub trait CoordinateUnit: Copy + PartialEq + Eq + core::fmt::Debug + 'static {}

/// Physical pixels in the Windows virtual-desktop coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DesktopPx;

impl CoordinateUnit for DesktopPx {}

/// Pixels in the captured document coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocumentPx;

impl CoordinateUnit for DocumentPx {}

/// Device-independent pixels used for UI layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Dip;

impl CoordinateUnit for Dip {}

/// Errors produced while constructing validated geometry.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum GeometryError {
    /// A coordinate, dimension, or scale was not finite.
    #[error("geometry values must be finite")]
    NonFinite,
    /// A size contained a negative dimension.
    #[error("size dimensions cannot be negative")]
    NegativeSize,
    /// Rectangle maximum edges preceded their minimum edges.
    #[error("rectangle maximum edges cannot precede minimum edges")]
    ReversedEdges,
    /// Scale factors must be positive.
    #[error("scale factors must be greater than zero")]
    NonPositiveScale,
}

/// A point in coordinate space `U`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Point<U: CoordinateUnit> {
    x: f64,
    y: f64,
    #[serde(skip)]
    unit: PhantomData<fn() -> U>,
}

impl<'de, U: CoordinateUnit> Deserialize<'de> for Point<U> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = PointWire::deserialize(deserializer)?;
        Self::new(value.x, value.y).map_err(serde::de::Error::custom)
    }
}

impl<U: CoordinateUnit> Point<U> {
    /// Constructs a finite point.
    pub fn new(x: f64, y: f64) -> Result<Self, GeometryError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(GeometryError::NonFinite);
        }

        Ok(Self::from_finite(x, y))
    }

    const fn from_finite(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            unit: PhantomData,
        }
    }

    /// Returns the horizontal coordinate.
    pub const fn x(self) -> f64 {
        self.x
    }

    /// Returns the vertical coordinate.
    pub const fn y(self) -> f64 {
        self.y
    }
}

/// A displacement in coordinate space `U`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Vector<U: CoordinateUnit> {
    dx: f64,
    dy: f64,
    #[serde(skip)]
    unit: PhantomData<fn() -> U>,
}

impl<'de, U: CoordinateUnit> Deserialize<'de> for Vector<U> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = VectorWire::deserialize(deserializer)?;
        Self::new(value.dx, value.dy).map_err(serde::de::Error::custom)
    }
}

impl<U: CoordinateUnit> Vector<U> {
    /// Constructs a finite vector.
    pub fn new(dx: f64, dy: f64) -> Result<Self, GeometryError> {
        if !dx.is_finite() || !dy.is_finite() {
            return Err(GeometryError::NonFinite);
        }

        Ok(Self::from_finite(dx, dy))
    }

    pub(crate) const fn from_finite(dx: f64, dy: f64) -> Self {
        Self {
            dx,
            dy,
            unit: PhantomData,
        }
    }

    /// Returns the horizontal displacement.
    pub const fn dx(self) -> f64 {
        self.dx
    }

    /// Returns the vertical displacement.
    pub const fn dy(self) -> f64 {
        self.dy
    }
}

/// A non-negative size in coordinate space `U`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Size<U: CoordinateUnit> {
    width: f64,
    height: f64,
    #[serde(skip)]
    unit: PhantomData<fn() -> U>,
}

impl<'de, U: CoordinateUnit> Deserialize<'de> for Size<U> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = SizeWire::deserialize(deserializer)?;
        Self::new(value.width, value.height).map_err(serde::de::Error::custom)
    }
}

impl<U: CoordinateUnit> Size<U> {
    /// Constructs a finite, non-negative size.
    pub fn new(width: f64, height: f64) -> Result<Self, GeometryError> {
        if !width.is_finite() || !height.is_finite() {
            return Err(GeometryError::NonFinite);
        }
        if width < 0.0 || height < 0.0 {
            return Err(GeometryError::NegativeSize);
        }

        Ok(Self::from_validated(width, height))
    }

    pub(crate) const fn from_validated(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            unit: PhantomData,
        }
    }

    /// Returns the width.
    pub const fn width(self) -> f64 {
        self.width
    }

    /// Returns the height.
    pub const fn height(self) -> f64 {
        self.height
    }

    /// Returns whether either dimension is zero.
    pub fn is_empty(self) -> bool {
        self.width == 0.0 || self.height == 0.0
    }
}

/// A half-open rectangle: `[left, right) × [top, bottom)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(bound = "")]
pub struct Rect<U: CoordinateUnit> {
    origin: Point<U>,
    size: Size<U>,
}

impl<U: CoordinateUnit> Rect<U> {
    /// Constructs a rectangle from validated origin and size values.
    pub const fn new(origin: Point<U>, size: Size<U>) -> Self {
        Self { origin, size }
    }

    /// Constructs a rectangle from an origin and dimensions.
    pub fn from_xywh(x: f64, y: f64, width: f64, height: f64) -> Result<Self, GeometryError> {
        Ok(Self::new(Point::new(x, y)?, Size::new(width, height)?))
    }

    /// Constructs a rectangle from half-open edge coordinates.
    pub fn from_edges(left: f64, top: f64, right: f64, bottom: f64) -> Result<Self, GeometryError> {
        if !left.is_finite() || !top.is_finite() || !right.is_finite() || !bottom.is_finite() {
            return Err(GeometryError::NonFinite);
        }
        if right < left || bottom < top {
            return Err(GeometryError::ReversedEdges);
        }

        Ok(Self::from_validated_edges(left, top, right, bottom))
    }

    pub(crate) fn from_validated_edges(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self::new(
            Point::from_finite(left, top),
            Size::from_validated(right - left, bottom - top),
        )
    }

    /// Returns the rectangle origin.
    pub const fn origin(self) -> Point<U> {
        self.origin
    }

    /// Returns the rectangle size.
    pub const fn size(self) -> Size<U> {
        self.size
    }

    /// Returns the inclusive minimum horizontal edge.
    pub const fn left(self) -> f64 {
        self.origin.x
    }

    /// Returns the inclusive minimum vertical edge.
    pub const fn top(self) -> f64 {
        self.origin.y
    }

    /// Returns the exclusive maximum horizontal edge.
    pub fn right(self) -> f64 {
        self.origin.x + self.size.width
    }

    /// Returns the exclusive maximum vertical edge.
    pub fn bottom(self) -> f64 {
        self.origin.y + self.size.height
    }

    /// Returns the rectangle center.
    pub fn center(self) -> Point<U> {
        Point::from_finite(
            self.left() + self.size.width / 2.0,
            self.top() + self.size.height / 2.0,
        )
    }

    /// Returns whether the rectangle has no area.
    pub fn is_empty(self) -> bool {
        self.size.is_empty()
    }

    /// Tests a point using half-open edge semantics.
    pub fn contains_point(self, point: Point<U>) -> bool {
        point.x >= self.left()
            && point.x < self.right()
            && point.y >= self.top()
            && point.y < self.bottom()
    }

    /// Tests whether `other`, including an empty rectangle, lies within this rectangle.
    pub fn contains_rect(self, other: Self) -> bool {
        other.left() >= self.left()
            && other.top() >= self.top()
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// Returns the positive-area intersection, or `None` for disjoint/touching rectangles.
    pub fn intersection(self, other: Self) -> Option<Self> {
        let left = self.left().max(other.left());
        let top = self.top().max(other.top());
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());

        (right > left && bottom > top).then(|| Self::from_validated_edges(left, top, right, bottom))
    }
}

/// Rounding used when mapping a point between coordinate spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointRounding {
    /// Preserve fractional coordinates.
    Exact,
    /// Round each coordinate toward negative infinity.
    Floor,
    /// Round each coordinate toward positive infinity.
    Ceil,
    /// Round each coordinate to the nearest integer.
    Nearest,
}

/// Edge-rounding policy used when mapping a half-open rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RectRounding {
    /// Preserve fractional edges.
    Exact,
    /// Round minimum edges down and maximum edges up to enclose the source.
    Enclose,
    /// Round minimum edges up and maximum edges down to remain inside the source.
    Inside,
    /// Round all edges to the nearest integer.
    Nearest,
}

/// A positive, axis-aligned conversion between coordinate spaces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale<From: CoordinateUnit, To: CoordinateUnit> {
    x: f64,
    y: f64,
    units: PhantomData<fn(From) -> To>,
}

impl<From: CoordinateUnit, To: CoordinateUnit> Scale<From, To> {
    /// Constructs an axis-aligned scale with positive finite factors.
    pub fn new(x: f64, y: f64) -> Result<Self, GeometryError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(GeometryError::NonFinite);
        }
        if x <= 0.0 || y <= 0.0 {
            return Err(GeometryError::NonPositiveScale);
        }

        Ok(Self {
            x,
            y,
            units: PhantomData,
        })
    }

    /// Constructs a uniform scale.
    pub fn uniform(factor: f64) -> Result<Self, GeometryError> {
        Self::new(factor, factor)
    }

    /// Returns the horizontal scale factor.
    pub const fn x(self) -> f64 {
        self.x
    }

    /// Returns the vertical scale factor.
    pub const fn y(self) -> f64 {
        self.y
    }

    /// Maps a point with the requested rounding policy.
    pub fn map_point(self, point: Point<From>, rounding: PointRounding) -> Point<To> {
        Point::from_finite(
            round(point.x * self.x, rounding),
            round(point.y * self.y, rounding),
        )
    }

    /// Maps a half-open rectangle.
    ///
    /// `Inside` returns `None` when no positive-area rectangle remains after rounding.
    pub fn map_rect(self, rect: Rect<From>, rounding: RectRounding) -> Option<Rect<To>> {
        let (left, top, right, bottom) = match rounding {
            RectRounding::Exact => (
                rect.left() * self.x,
                rect.top() * self.y,
                rect.right() * self.x,
                rect.bottom() * self.y,
            ),
            RectRounding::Enclose => (
                (rect.left() * self.x).floor(),
                (rect.top() * self.y).floor(),
                (rect.right() * self.x).ceil(),
                (rect.bottom() * self.y).ceil(),
            ),
            RectRounding::Inside => (
                (rect.left() * self.x).ceil(),
                (rect.top() * self.y).ceil(),
                (rect.right() * self.x).floor(),
                (rect.bottom() * self.y).floor(),
            ),
            RectRounding::Nearest => (
                (rect.left() * self.x).round(),
                (rect.top() * self.y).round(),
                (rect.right() * self.x).round(),
                (rect.bottom() * self.y).round(),
            ),
        };

        if right <= left || bottom <= top {
            return None;
        }

        Some(Rect::from_validated_edges(left, top, right, bottom))
    }
}

fn round(value: f64, rounding: PointRounding) -> f64 {
    match rounding {
        PointRounding::Exact => value,
        PointRounding::Floor => value.floor(),
        PointRounding::Ceil => value.ceil(),
        PointRounding::Nearest => value.round(),
    }
}

#[derive(Deserialize)]
struct PointWire {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct VectorWire {
    dx: f64,
    dy: f64,
}

#[derive(Deserialize)]
struct SizeWire {
    width: f64,
    height: f64,
}

/// A point in virtual-desktop physical pixels.
pub type DesktopPoint = Point<DesktopPx>;
/// A size in virtual-desktop physical pixels.
pub type DesktopSize = Size<DesktopPx>;
/// A rectangle in virtual-desktop physical pixels.
pub type DesktopRect = Rect<DesktopPx>;
/// A point in document pixels.
pub type DocumentPoint = Point<DocumentPx>;
/// A size in document pixels.
pub type DocumentSize = Size<DocumentPx>;
/// A rectangle in document pixels.
pub type DocumentRect = Rect<DocumentPx>;
/// A point in UI device-independent pixels.
pub type DipPoint = Point<Dip>;
/// A size in UI device-independent pixels.
pub type DipSize = Size<Dip>;
/// A rectangle in UI device-independent pixels.
pub type DipRect = Rect<Dip>;
