//! Pure capture-selection and pixel composition helpers.

use runeshot_capture::{DisplayId, PhysicalRect, PixelFormat as CapturePixelFormat, WindowId};
use runeshot_domain::DocumentRect;
use runeshot_export::{BlitMode, PixelFormat, PixelSurface, Rgba8, SurfaceError};
use runeshot_platform_windows::{CapturedImage, WindowsInventory, WindowsInventorySnapshot};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureSelection {
    Region(PhysicalRect),
    Window(WindowId),
    Display(DisplayId),
}

#[derive(Debug)]
pub struct DisplaySurface<'a> {
    pub bounds: PhysicalRect,
    pub surface: &'a PixelSurface,
}

pub fn physical_rect(rect: DocumentRect) -> Result<PhysicalRect, PixelWorkflowError> {
    let left = floor_i32(rect.left())?;
    let top = floor_i32(rect.top())?;
    let right = ceil_i64(rect.right())?;
    let bottom = ceil_i64(rect.bottom())?;
    let width =
        u32::try_from(right - i64::from(left)).map_err(|_| PixelWorkflowError::GeometryOverflow)?;
    let height =
        u32::try_from(bottom - i64::from(top)).map_err(|_| PixelWorkflowError::GeometryOverflow)?;
    PhysicalRect::new(left, top, width, height).ok_or(PixelWorkflowError::GeometryOverflow)
}

pub fn resolve_selection(
    selection: CaptureSelection,
    inventory: &WindowsInventory,
) -> Result<PhysicalRect, PixelWorkflowError> {
    match selection {
        CaptureSelection::Region(bounds) => {
            if inventory
                .displays
                .iter()
                .any(|display| intersects(display.bounds, bounds))
            {
                Ok(bounds)
            } else {
                Err(PixelWorkflowError::RegionOutsideDesktop)
            }
        }
        CaptureSelection::Window(id) => inventory
            .windows
            .iter()
            .find(|window| window.id == id && window.is_capture_candidate())
            .map(|window| window.bounds)
            .ok_or(PixelWorkflowError::UnknownWindow(id)),
        CaptureSelection::Display(id) => inventory
            .displays
            .iter()
            .find(|display| display.id == id)
            .map(|display| display.bounds)
            .ok_or(PixelWorkflowError::UnknownDisplay(id)),
    }
}

pub fn captured_surface(image: &CapturedImage) -> Result<PixelSurface, PixelWorkflowError> {
    let format = match image.pixel_format() {
        CapturePixelFormat::Bgra8Unorm => PixelFormat::Bgra8,
        CapturePixelFormat::Rgba8Unorm => PixelFormat::Rgba8,
        _ => return Err(PixelWorkflowError::UnsupportedPixelFormat),
    };
    PixelSurface::from_bytes(
        image.size().width(),
        image.size().height(),
        usize::try_from(image.row_stride()).map_err(|_| PixelWorkflowError::GeometryOverflow)?,
        format,
        image.bytes().to_vec(),
    )
    .map_err(Into::into)
}

/// Transfers an owned WGC readback directly into the editor surface without cloning its bytes.
pub fn captured_surface_owned(image: CapturedImage) -> Result<PixelSurface, PixelWorkflowError> {
    let format = match image.pixel_format() {
        CapturePixelFormat::Bgra8Unorm => PixelFormat::Bgra8,
        CapturePixelFormat::Rgba8Unorm => PixelFormat::Rgba8,
        _ => return Err(PixelWorkflowError::UnsupportedPixelFormat),
    };
    let width = image.size().width();
    let height = image.size().height();
    let stride =
        usize::try_from(image.row_stride()).map_err(|_| PixelWorkflowError::GeometryOverflow)?;
    PixelSurface::from_bytes(width, height, stride, format, image.into_bytes()).map_err(Into::into)
}

/// Composes physical-display images directly into a selection-sized output.
///
/// The old implementation first allocated the union of every source display and cropped it. A
/// narrow cross-monitor selection could therefore allocate two full displays plus the final crop.
/// Signed blit offsets let the destination clip every source to the selection without an
/// intermediate virtual-desktop surface.
pub fn compose_selection(
    displays: &[DisplaySurface<'_>],
    selection: PhysicalRect,
) -> Result<PixelSurface, PixelWorkflowError> {
    if displays.is_empty() {
        return Err(PixelWorkflowError::NoDisplays);
    }
    validate_display_dimensions(displays)?;
    if !displays
        .iter()
        .any(|display| intersects(display.bounds, selection))
    {
        return Err(PixelWorkflowError::RegionOutsideDesktop);
    }
    let mut composed = PixelSurface::new(
        selection.size().width(),
        selection.size().height(),
        PixelFormat::Rgba8,
        Rgba8::TRANSPARENT,
    )?;
    for display in displays {
        composed.blit(
            display.surface,
            i64::from(display.bounds.x()) - i64::from(selection.x()),
            i64::from(display.bounds.y()) - i64::from(selection.y()),
            BlitMode::Copy,
        )?;
    }
    Ok(composed)
}

pub fn compose_frozen_selection(
    inventory: &WindowsInventorySnapshot,
    snapshot: &runeshot_platform_windows::FrozenDesktopSnapshot,
    selection: CaptureSelection,
) -> Result<PixelSurface, PixelWorkflowError> {
    let bounds = resolve_selection(selection, inventory.inventory())?;
    let owned = snapshot
        .displays()
        .iter()
        .map(|display| Ok((display.bounds, captured_surface(&display.image)?)))
        .collect::<Result<Vec<_>, PixelWorkflowError>>()?;
    let borrowed = owned
        .iter()
        .map(|(bounds, surface)| DisplaySurface {
            bounds: *bounds,
            surface,
        })
        .collect::<Vec<_>>();
    compose_selection(&borrowed, bounds)
}

fn validate_display_dimensions(displays: &[DisplaySurface<'_>]) -> Result<(), PixelWorkflowError> {
    for display in displays {
        if display.bounds.size().width() != display.surface.width()
            || display.bounds.size().height() != display.surface.height()
        {
            return Err(PixelWorkflowError::DisplaySizeMismatch);
        }
    }
    Ok(())
}

fn intersects(left: PhysicalRect, right: PhysicalRect) -> bool {
    let edge = |rect: PhysicalRect| {
        (
            i64::from(rect.x()),
            i64::from(rect.y()),
            i64::from(rect.x()) + i64::from(rect.size().width()),
            i64::from(rect.y()) + i64::from(rect.size().height()),
        )
    };
    let (left_x, left_y, left_right, left_bottom) = edge(left);
    let (right_x, right_y, right_right, right_bottom) = edge(right);
    left_x < right_right && right_x < left_right && left_y < right_bottom && right_y < left_bottom
}

#[allow(clippy::cast_possible_truncation)]
fn floor_i32(value: f64) -> Result<i32, PixelWorkflowError> {
    let rounded = value.floor();
    if value.is_finite() && rounded >= f64::from(i32::MIN) && rounded <= f64::from(i32::MAX) {
        Ok(rounded as i32)
    } else {
        Err(PixelWorkflowError::GeometryOverflow)
    }
}

#[allow(clippy::cast_possible_truncation)]
fn ceil_i64(value: f64) -> Result<i64, PixelWorkflowError> {
    let rounded = value.ceil();
    if value.is_finite()
        && (-9_223_372_036_854_775_808.0..=9_223_372_036_854_775_807.0).contains(&rounded)
    {
        Ok(rounded as i64)
    } else {
        Err(PixelWorkflowError::GeometryOverflow)
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum PixelWorkflowError {
    #[error("the frozen desktop contains no displays")]
    NoDisplays,
    #[error("captured display pixels do not match inventory bounds")]
    DisplaySizeMismatch,
    #[error("capture uses a pixel format unsupported by the editor")]
    UnsupportedPixelFormat,
    #[error("the selected region is outside the captured desktop")]
    RegionOutsideDesktop,
    #[error("display {0:?} is absent from this inventory generation")]
    UnknownDisplay(DisplayId),
    #[error("window {0:?} is absent or not captureable in this inventory generation")]
    UnknownWindow(WindowId),
    #[error("capture geometry overflowed its supported integer range")]
    GeometryOverflow,
    #[error(transparent)]
    Surface(#[from] SurfaceError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use runeshot_export::Rgba8;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect {
        PhysicalRect::new(x, y, width, height).unwrap()
    }

    fn color(red: u8, green: u8, blue: u8) -> Rgba8 {
        Rgba8 {
            red,
            green,
            blue,
            alpha: u8::MAX,
        }
    }

    #[test]
    fn cross_monitor_crop_preserves_negative_virtual_coordinates() {
        let red = PixelSurface::new(2, 2, PixelFormat::Bgra8, color(255, 0, 0)).unwrap();
        let blue = PixelSurface::new(3, 2, PixelFormat::Rgba8, color(0, 0, 255)).unwrap();
        let displays = [
            DisplaySurface {
                bounds: rect(-2, 0, 2, 2),
                surface: &red,
            },
            DisplaySurface {
                bounds: rect(0, 0, 3, 2),
                surface: &blue,
            },
        ];

        let crop = compose_selection(&displays, rect(-1, 0, 3, 2)).unwrap();
        assert_eq!((crop.width(), crop.height()), (3, 2));
        assert_eq!(crop.pixel(0, 0).unwrap(), color(255, 0, 0));
        assert_eq!(crop.pixel(1, 0).unwrap(), color(0, 0, 255));
        assert_eq!(crop.pixel(2, 1).unwrap(), color(0, 0, 255));
    }

    #[test]
    fn crop_rejects_outside_and_mismatched_display_pixels() {
        let surface = PixelSurface::new(2, 2, PixelFormat::Rgba8, color(0, 0, 0)).unwrap();
        let mismatch = [DisplaySurface {
            bounds: rect(0, 0, 3, 2),
            surface: &surface,
        }];
        assert_eq!(
            compose_selection(&mismatch, rect(0, 0, 1, 1)),
            Err(PixelWorkflowError::DisplaySizeMismatch)
        );

        let valid = [DisplaySurface {
            bounds: rect(-2, -2, 2, 2),
            surface: &surface,
        }];
        assert_eq!(
            compose_selection(&valid, rect(-3, -2, 1, 1)),
            Err(PixelWorkflowError::RegionOutsideDesktop)
        );
    }

    #[test]
    fn document_rect_conversion_encloses_fractional_edges_and_preserves_negative_origins() {
        let document = DocumentRect::from_xywh(-1_920.0, -100.0, 2_560.0, 1_440.0).unwrap();
        assert_eq!(
            physical_rect(document).unwrap(),
            rect(-1_920, -100, 2_560, 1_440)
        );
        let fractional = DocumentRect::from_xywh(0.5, 0.0, 10.0, 10.0).unwrap();
        assert_eq!(physical_rect(fractional).unwrap(), rect(0, 0, 11, 10));
    }
}
