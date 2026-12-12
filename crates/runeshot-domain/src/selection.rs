//! Editable capture-selection geometry.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::geometry::{CoordinateUnit, GeometryError, Rect, Size, Vector};

/// One of the eight resize handles around a rectangular selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionHandle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

impl SelectionHandle {
    const fn moves_west(self) -> bool {
        matches!(self, Self::NorthWest | Self::SouthWest | Self::West)
    }

    const fn moves_east(self) -> bool {
        matches!(self, Self::NorthEast | Self::SouthEast | Self::East)
    }

    const fn moves_north(self) -> bool {
        matches!(self, Self::NorthWest | Self::NorthEast | Self::North)
    }

    const fn moves_south(self) -> bool {
        matches!(self, Self::SouthWest | Self::SouthEast | Self::South)
    }

    const fn moves_horizontally(self) -> bool {
        self.moves_west() || self.moves_east()
    }

    const fn moves_vertically(self) -> bool {
        self.moves_north() || self.moves_south()
    }
}

/// Optional modifiers applied during a resize drag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResizeConstraints {
    /// Keep the selection's starting aspect ratio.
    pub lock_aspect: bool,
    /// Keep the selection's center fixed.
    pub from_center: bool,
}

/// A keyboard direction used to nudge a selection or handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Selection construction or input errors.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum SelectionError {
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error("selection bounds must have positive area")]
    EmptyBounds,
    #[error("selection must have positive area")]
    EmptySelection,
    #[error("minimum selection dimensions must be greater than zero")]
    EmptyMinimumSize,
    #[error("minimum selection size exceeds the available bounds")]
    MinimumSizeExceedsBounds,
    #[error("selection is outside its bounds")]
    OutsideBounds,
    #[error("selection is smaller than its minimum size")]
    BelowMinimumSize,
    #[error("nudge amount must be finite and non-negative")]
    InvalidNudgeAmount,
}

/// A rectangular selection constrained to capture bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Selection<U: CoordinateUnit> {
    rect: Rect<U>,
    bounds: Rect<U>,
    minimum_size: Size<U>,
}

impl<U: CoordinateUnit> Selection<U> {
    /// Constructs a validated selection.
    pub fn new(
        rect: Rect<U>,
        bounds: Rect<U>,
        minimum_size: Size<U>,
    ) -> Result<Self, SelectionError> {
        if bounds.is_empty() {
            return Err(SelectionError::EmptyBounds);
        }
        if rect.is_empty() {
            return Err(SelectionError::EmptySelection);
        }
        if minimum_size.is_empty() {
            return Err(SelectionError::EmptyMinimumSize);
        }
        if minimum_size.width() > bounds.size().width()
            || minimum_size.height() > bounds.size().height()
        {
            return Err(SelectionError::MinimumSizeExceedsBounds);
        }
        if !bounds.contains_rect(rect) {
            return Err(SelectionError::OutsideBounds);
        }
        if rect.size().width() < minimum_size.width()
            || rect.size().height() < minimum_size.height()
        {
            return Err(SelectionError::BelowMinimumSize);
        }

        Ok(Self {
            rect,
            bounds,
            minimum_size,
        })
    }

    /// Returns the current selection rectangle.
    pub const fn rect(self) -> Rect<U> {
        self.rect
    }

    /// Returns the bounds that constrain the selection.
    pub const fn bounds(self) -> Rect<U> {
        self.bounds
    }

    /// Returns the selection's minimum size.
    pub const fn minimum_size(self) -> Size<U> {
        self.minimum_size
    }

    /// Moves the selection, clamping it to its bounds.
    ///
    /// Returns whether the rectangle changed.
    pub fn move_by(&mut self, delta: Vector<U>) -> bool {
        let old = self.rect;
        let width = old.size().width();
        let height = old.size().height();
        let left = (old.left() + delta.dx()).clamp(self.bounds.left(), self.bounds.right() - width);
        let top = (old.top() + delta.dy()).clamp(self.bounds.top(), self.bounds.bottom() - height);
        self.rect = Rect::from_validated_edges(left, top, left + width, top + height);
        self.rect != old
    }

    /// Moves the selection by a keyboard-friendly amount.
    pub fn nudge(&mut self, direction: Direction, amount: f64) -> Result<bool, SelectionError> {
        let delta = nudge_vector(direction, amount)?;
        Ok(self.move_by(delta))
    }

    /// Nudges one resize handle using the same resize constraints as pointer input.
    pub fn nudge_handle(
        &mut self,
        handle: SelectionHandle,
        direction: Direction,
        amount: f64,
        constraints: ResizeConstraints,
    ) -> Result<bool, SelectionError> {
        let delta = nudge_vector(direction, amount)?;
        Ok(self.resize_by(handle, delta, constraints))
    }

    /// Resizes from one of eight handles, enforcing minimum size and capture bounds.
    ///
    /// For edge handles with aspect locking, the companion dimension grows around its center.
    /// For corner handles, the pointer axis with the greatest relative change controls scale.
    pub fn resize_by(
        &mut self,
        handle: SelectionHandle,
        delta: Vector<U>,
        constraints: ResizeConstraints,
    ) -> bool {
        let old = self.rect;
        let width = old.size().width();
        let height = old.size().height();
        let multiplier = if constraints.from_center { 2.0 } else { 1.0 };

        let mut target_width = width;
        let mut target_height = height;
        if handle.moves_west() {
            target_width -= multiplier * delta.dx();
        } else if handle.moves_east() {
            target_width += multiplier * delta.dx();
        }
        if handle.moves_north() {
            target_height -= multiplier * delta.dy();
        } else if handle.moves_south() {
            target_height += multiplier * delta.dy();
        }

        let center = old.center();
        let max_width = if constraints.from_center || !handle.moves_horizontally() {
            2.0 * (center.x() - self.bounds.left()).min(self.bounds.right() - center.x())
        } else if handle.moves_west() {
            old.right() - self.bounds.left()
        } else {
            self.bounds.right() - old.left()
        };
        let max_height = if constraints.from_center || !handle.moves_vertically() {
            2.0 * (center.y() - self.bounds.top()).min(self.bounds.bottom() - center.y())
        } else if handle.moves_north() {
            old.bottom() - self.bounds.top()
        } else {
            self.bounds.bottom() - old.top()
        };

        if constraints.lock_aspect {
            let width_scale = target_width / width;
            let height_scale = target_height / height;
            let target_scale = if handle.moves_horizontally() && handle.moves_vertically() {
                if (width_scale - 1.0).abs() >= (height_scale - 1.0).abs() {
                    width_scale
                } else {
                    height_scale
                }
            } else if handle.moves_horizontally() {
                width_scale
            } else {
                height_scale
            };
            let min_scale =
                (self.minimum_size.width() / width).max(self.minimum_size.height() / height);
            let max_scale = (max_width / width).min(max_height / height);
            let scale = target_scale.clamp(min_scale, max_scale);
            target_width = width * scale;
            target_height = height * scale;
        } else {
            target_width = target_width.clamp(self.minimum_size.width(), max_width);
            target_height = target_height.clamp(self.minimum_size.height(), max_height);
        }

        let left = if constraints.from_center || !handle.moves_horizontally() {
            center.x() - target_width / 2.0
        } else if handle.moves_west() {
            old.right() - target_width
        } else {
            old.left()
        };
        let top = if constraints.from_center || !handle.moves_vertically() {
            center.y() - target_height / 2.0
        } else if handle.moves_north() {
            old.bottom() - target_height
        } else {
            old.top()
        };

        self.rect = Rect::from_validated_edges(left, top, left + target_width, top + target_height);
        self.rect != old
    }
}

fn nudge_vector<U: CoordinateUnit>(
    direction: Direction,
    amount: f64,
) -> Result<Vector<U>, SelectionError> {
    if !amount.is_finite() || amount < 0.0 {
        return Err(SelectionError::InvalidNudgeAmount);
    }

    Ok(match direction {
        Direction::Left => Vector::from_finite(-amount, 0.0),
        Direction::Right => Vector::from_finite(amount, 0.0),
        Direction::Up => Vector::from_finite(0.0, -amount),
        Direction::Down => Vector::from_finite(0.0, amount),
    })
}
