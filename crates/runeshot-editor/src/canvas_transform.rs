//! Platform-independent canvas viewport, zoom, and coordinate conversion.

use runeshot_domain::{DipPoint, DipRect, DocumentPoint, DocumentRect, DocumentSize};
use thiserror::Error;

/// Smallest supported manual zoom, expressed as physical display pixels per document pixel.
pub const MIN_MANUAL_ZOOM: f64 = 0.05;
/// Largest supported manual zoom, expressed as physical display pixels per document pixel.
pub const MAX_MANUAL_ZOOM: f64 = 64.0;

/// Zoom policy for one document view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CanvasZoom {
    /// Continuously contain the entire document in the current viewport.
    Fit,
    /// Physical display pixels per document pixel. `1.0` is actual pixels (100%).
    Manual(f64),
}

/// A displacement in device-independent pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DipDelta {
    pub x: f64,
    pub y: f64,
}

impl DipDelta {
    pub fn new(x: f64, y: f64) -> Result<Self, CanvasTransformError> {
        if x.is_finite() && y.is_finite() {
            Ok(Self { x, y })
        } else {
            Err(CanvasTransformError::NonFinitePan)
        }
    }
}

/// Valid center-point range while a manually zoomed document overflows its viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBounds {
    pub min_center_x: f64,
    pub max_center_x: f64,
    pub min_center_y: f64,
    pub max_center_y: f64,
}

/// One authoritative transform for a document window.
///
/// The stored center is a document-space point. This makes a manual zoom stable across viewport
/// changes and lets resize preserve the point at the viewport center without accumulating scale
/// or translation error.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasTransform {
    viewport: DipRect,
    bounds: DocumentRect,
    dpi_scale: f64,
    zoom: CanvasZoom,
    center: DocumentPoint,
    quarter_turns: u8,
}

impl CanvasTransform {
    pub fn new(
        viewport: DipRect,
        document_size: DocumentSize,
        dpi_scale: f64,
    ) -> Result<Self, CanvasTransformError> {
        validate_viewport(viewport)?;
        validate_document(document_size)?;
        validate_dpi(dpi_scale)?;
        let bounds =
            DocumentRect::from_xywh(0.0, 0.0, document_size.width(), document_size.height())
                .expect("validated document bounds");
        Ok(Self {
            viewport,
            bounds,
            dpi_scale,
            zoom: CanvasZoom::Fit,
            center: bounds.center(),
            quarter_turns: 0,
        })
    }

    #[must_use]
    pub const fn viewport(&self) -> DipRect {
        self.viewport
    }

    #[must_use]
    pub const fn document_size(&self) -> DocumentSize {
        self.bounds.size()
    }

    pub const fn document_bounds(&self) -> DocumentRect {
        self.bounds
    }

    /// Keep source coordinates stable when annotations add space to the canvas.
    pub fn set_document_bounds(&mut self, bounds: DocumentRect) {
        if !bounds.is_empty() && self.bounds != bounds {
            self.bounds = bounds;
            self.finish_view_change();
        }
    }

    #[must_use]
    pub const fn dpi_scale(&self) -> f64 {
        self.dpi_scale
    }

    #[must_use]
    pub const fn zoom(&self) -> CanvasZoom {
        self.zoom
    }

    #[must_use]
    pub const fn center_document_point(&self) -> DocumentPoint {
        self.center
    }

    pub const fn quarter_turns(&self) -> u8 {
        self.quarter_turns
    }

    pub fn set_quarter_turns(&mut self, turns: u8) {
        if self.quarter_turns != turns % 4 {
            self.quarter_turns = turns % 4;
            self.finish_view_change();
        }
    }

    /// Device-independent pixels drawn for one document pixel.
    #[must_use]
    pub fn dip_scale(&self) -> f64 {
        match self.zoom {
            CanvasZoom::Fit => self.fit_dip_scale(),
            CanvasZoom::Manual(physical_zoom) => physical_zoom / self.dpi_scale,
        }
    }

    /// Physical display pixels drawn for one document pixel.
    #[must_use]
    pub fn physical_zoom(&self) -> f64 {
        self.dip_scale() * self.dpi_scale
    }

    #[must_use]
    pub fn fit_dip_scale(&self) -> f64 {
        let (width, height) = self.source_viewport_spans();
        (width / self.bounds.size().width()).min(height / self.bounds.size().height())
    }

    /// Replaces the live canvas viewport. Fit recomputes from it; manual zoom preserves center.
    pub fn set_viewport(&mut self, viewport: DipRect) -> Result<(), CanvasTransformError> {
        validate_viewport(viewport)?;
        self.viewport = viewport;
        self.finish_view_change();
        Ok(())
    }

    /// Updates monitor scale without changing manual physical zoom.
    pub fn set_dpi_scale(&mut self, dpi_scale: f64) -> Result<(), CanvasTransformError> {
        validate_dpi(dpi_scale)?;
        self.dpi_scale = dpi_scale;
        self.finish_view_change();
        Ok(())
    }

    /// Atomically updates viewport geometry and monitor scale, then clamps manual state once.
    ///
    /// Host and UI integration must use this path when both values belong to one native monitor
    /// transition. Applying the two single setters in sequence can temporarily narrow the valid
    /// scroll range and discard a center point that is valid in the final combined geometry.
    pub fn set_viewport_and_dpi(
        &mut self,
        viewport: DipRect,
        dpi_scale: f64,
    ) -> Result<(), CanvasTransformError> {
        validate_viewport(viewport)?;
        validate_dpi(dpi_scale)?;
        self.viewport = viewport;
        self.dpi_scale = dpi_scale;
        self.finish_view_change();
        Ok(())
    }

    /// Returns to continuously recomputed Fit and centers the complete document.
    pub fn set_fit(&mut self) {
        self.zoom = CanvasZoom::Fit;
        self.center = self.bounds.center();
    }

    /// Selects 100%: one document pixel maps to one physical display pixel.
    pub fn set_actual_pixels(&mut self) {
        self.zoom = CanvasZoom::Manual(1.0);
        self.clamp_center();
    }

    /// Sets manual physical zoom while preserving the document point under `anchor`.
    pub fn set_manual_zoom_around(
        &mut self,
        physical_zoom: f64,
        anchor: DipPoint,
    ) -> Result<(), CanvasTransformError> {
        validate_zoom(physical_zoom)?;
        let anchor_document = self.viewport_to_document(anchor);
        self.zoom = CanvasZoom::Manual(physical_zoom);
        let scale = self.dip_scale();
        let viewport_center = self.viewport.center();
        let (dx, dy) = turn_delta(
            anchor.x() - viewport_center.x(),
            anchor.y() - viewport_center.y(),
            4 - self.quarter_turns,
        );
        self.center = DocumentPoint::new(
            anchor_document.x() - dx / scale,
            anchor_document.y() - dy / scale,
        )
        .expect("validated finite zoom and geometry produce a finite center");
        self.clamp_center();
        Ok(())
    }

    /// Applies one Windows-style wheel delta around the pointer and enters manual zoom.
    pub fn zoom_by_wheel(
        &mut self,
        wheel_delta: f64,
        anchor: DipPoint,
    ) -> Result<(), CanvasTransformError> {
        if !wheel_delta.is_finite() {
            return Err(CanvasTransformError::NonFiniteWheelDelta);
        }
        if wheel_delta == 0.0 {
            return Ok(());
        }
        let current = self.physical_zoom();
        if self.zoom == CanvasZoom::Fit
            && ((current > MAX_MANUAL_ZOOM && wheel_delta > 0.0)
                || (current < MIN_MANUAL_ZOOM && wheel_delta < 0.0))
        {
            // An extreme Fit scale may legitimately sit outside the supported manual range.
            // Moving farther out must not clamp to the opposite side of the current scale and
            // visually reverse the requested wheel direction. Preserve Fit until the user moves
            // back toward the manual range.
            return Ok(());
        }
        let target =
            (current * wheel_zoom_factor(wheel_delta)).clamp(MIN_MANUAL_ZOOM, MAX_MANUAL_ZOOM);
        self.set_manual_zoom_around(target, anchor)
    }

    /// Moves the rendered document by a DIP delta, clamped to its scrollable extent.
    pub fn pan_by(&mut self, delta: DipDelta) -> Result<(), CanvasTransformError> {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return Err(CanvasTransformError::NonFinitePan);
        }
        // Fit contains and centers the complete document, so it has no scrollable extent. Keeping
        // it as Fit also prevents an extreme contain scale from bypassing manual zoom limits.
        if self.zoom == CanvasZoom::Fit {
            return Ok(());
        }
        let scale = self.dip_scale();
        let (dx, dy) = turn_delta(delta.x, delta.y, 4 - self.quarter_turns);
        self.center =
            DocumentPoint::new(self.center.x() - dx / scale, self.center.y() - dy / scale)
                .expect("validated pan and scale produce a finite center");
        self.clamp_center();
        Ok(())
    }

    /// Express a displacement along the displayed axes in source-image coordinates.
    pub fn viewport_delta_to_document(&self, delta: DipDelta) -> (f64, f64) {
        let (dx, dy) = turn_delta(delta.x, delta.y, 4 - self.quarter_turns);
        (dx / self.dip_scale(), dy / self.dip_scale())
    }

    #[must_use]
    pub fn document_to_viewport(&self, point: DocumentPoint) -> DipPoint {
        let scale = self.dip_scale();
        let viewport_center = self.viewport.center();
        let (dx, dy) = turn_delta(
            point.x() - self.center.x(),
            point.y() - self.center.y(),
            self.quarter_turns,
        );
        DipPoint::new(
            viewport_center.x() + dx * scale,
            viewport_center.y() + dy * scale,
        )
        .expect("validated transform maps finite document geometry to finite DIPs")
    }

    #[must_use]
    pub fn viewport_to_document(&self, point: DipPoint) -> DocumentPoint {
        let scale = self.dip_scale();
        let viewport_center = self.viewport.center();
        let (dx, dy) = turn_delta(
            point.x() - viewport_center.x(),
            point.y() - viewport_center.y(),
            4 - self.quarter_turns,
        );
        DocumentPoint::new(self.center.x() + dx / scale, self.center.y() + dy / scale)
            .expect("validated transform maps finite viewport geometry to finite document pixels")
    }

    /// The complete document bounds in viewport DIPs, including overflow outside the viewport.
    #[must_use]
    pub fn rendered_document_rect(&self) -> DipRect {
        self.document_rect_to_viewport(self.bounds)
    }

    pub fn document_rect_to_viewport(&self, rect: DocumentRect) -> DipRect {
        let a = self.document_to_viewport(rect.origin());
        let b = self.document_to_viewport(
            DocumentPoint::new(rect.right(), rect.bottom()).expect("validated document bounds"),
        );
        DipRect::from_edges(
            a.x().min(b.x()),
            a.y().min(b.y()),
            a.x().max(b.x()),
            a.y().max(b.y()),
        )
        .expect("projected rectangle has ordered edges")
    }

    /// The document-space portion currently visible through the viewport.
    #[must_use]
    pub fn visible_document_rect(&self) -> DocumentRect {
        self.viewport_document_rect()
            .intersection(self.bounds)
            .unwrap_or_else(|| {
                DocumentRect::from_xywh(self.bounds.left(), self.bounds.top(), 0.0, 0.0)
                    .expect("valid empty visible bounds")
            })
    }

    /// The viewport in source coordinates, including space beyond the image.
    pub fn viewport_document_rect(&self) -> DocumentRect {
        let top_left = self.viewport_to_document(self.viewport.origin());
        let bottom_right = self.viewport_to_document(
            DipPoint::new(self.viewport.right(), self.viewport.bottom())
                .expect("validated viewport edges are finite"),
        );
        DocumentRect::from_edges(
            top_left.x().min(bottom_right.x()),
            top_left.y().min(bottom_right.y()),
            top_left.x().max(bottom_right.x()),
            top_left.y().max(bottom_right.y()),
        )
        .expect("clamped visible bounds are ordered")
    }

    #[must_use]
    pub fn scroll_bounds(&self) -> ScrollBounds {
        let scale = self.dip_scale();
        let axis = |viewport_span: f64, start: f64, end: f64| {
            let document_span = end - start;
            let visible_half = viewport_span / (2.0 * scale);
            if visible_half * 2.0 >= document_span {
                let center = start.midpoint(end);
                (center, center)
            } else {
                (start + visible_half, end - visible_half)
            }
        };
        let (width, height) = self.source_viewport_spans();
        let (min_center_x, max_center_x) = axis(width, self.bounds.left(), self.bounds.right());
        let (min_center_y, max_center_y) = axis(height, self.bounds.top(), self.bounds.bottom());
        ScrollBounds {
            min_center_x,
            max_center_x,
            min_center_y,
            max_center_y,
        }
    }

    fn source_viewport_spans(&self) -> (f64, f64) {
        let size = self.viewport.size();
        if self.quarter_turns % 2 == 1 {
            (size.height(), size.width())
        } else {
            (size.width(), size.height())
        }
    }

    fn finish_view_change(&mut self) {
        if self.zoom == CanvasZoom::Fit {
            self.center = self.bounds.center();
        } else {
            self.clamp_center();
        }
    }

    fn clamp_center(&mut self) {
        let bounds = self.scroll_bounds();
        self.center = DocumentPoint::new(
            self.center
                .x()
                .clamp(bounds.min_center_x, bounds.max_center_x),
            self.center
                .y()
                .clamp(bounds.min_center_y, bounds.max_center_y),
        )
        .expect("validated scroll bounds produce a finite center");
    }
}

fn turn_delta(x: f64, y: f64, turns: u8) -> (f64, f64) {
    match turns % 4 {
        1 => (-y, x),
        2 => (-x, -y),
        3 => (y, -x),
        _ => (x, y),
    }
}

/// Multiplicative zoom factor for a high-resolution wheel delta.
///
/// Positive Windows wheel deltas zoom in. One conventional 120-unit notch changes zoom by 10%.
#[must_use]
pub fn wheel_zoom_factor(wheel_delta: f64) -> f64 {
    1.1_f64.powf(wheel_delta / 120.0)
}

fn validate_viewport(viewport: DipRect) -> Result<(), CanvasTransformError> {
    if viewport.is_empty() {
        Err(CanvasTransformError::EmptyViewport)
    } else {
        Ok(())
    }
}

fn validate_document(size: DocumentSize) -> Result<(), CanvasTransformError> {
    if size.is_empty() {
        Err(CanvasTransformError::EmptyDocument)
    } else {
        Ok(())
    }
}

fn validate_dpi(dpi_scale: f64) -> Result<(), CanvasTransformError> {
    if dpi_scale.is_finite() && dpi_scale > 0.0 {
        Ok(())
    } else {
        Err(CanvasTransformError::InvalidDpiScale)
    }
}

fn validate_zoom(physical_zoom: f64) -> Result<(), CanvasTransformError> {
    if physical_zoom.is_finite() && (MIN_MANUAL_ZOOM..=MAX_MANUAL_ZOOM).contains(&physical_zoom) {
        Ok(())
    } else {
        Err(CanvasTransformError::InvalidManualZoom)
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum CanvasTransformError {
    #[error("canvas viewport must have non-zero width and height")]
    EmptyViewport,
    #[error("document must have non-zero width and height")]
    EmptyDocument,
    #[error("DPI scale must be finite and greater than zero")]
    InvalidDpiScale,
    #[error("manual zoom must be finite and between 5% and 6400%")]
    InvalidManualZoom,
    #[error("pan delta must be finite")]
    NonFinitePan,
    #[error("wheel delta must be finite")]
    NonFiniteWheelDelta,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport(width: f64, height: f64) -> DipRect {
        DipRect::from_xywh(10.0, 20.0, width, height).unwrap()
    }

    fn document(width: f64, height: f64) -> DocumentSize {
        DocumentSize::new(width, height).unwrap()
    }

    fn point(x: f64, y: f64) -> DipPoint {
        DipPoint::new(x, y).unwrap()
    }

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1.0e-9, "{actual} != {expected}");
    }

    #[test]
    fn fit_is_width_limited_and_centered_without_crop() {
        let transform =
            CanvasTransform::new(viewport(800.0, 600.0), document(1_600.0, 900.0), 1.0).unwrap();
        let rect = transform.rendered_document_rect();
        close(transform.dip_scale(), 0.5);
        close(rect.left(), 10.0);
        close(rect.top(), 95.0);
        close(rect.size().width(), 800.0);
        close(rect.size().height(), 450.0);
        assert_eq!(
            transform.visible_document_rect(),
            DocumentRect::from_xywh(0.0, 0.0, 1_600.0, 900.0).unwrap()
        );
    }

    #[test]
    fn fit_is_height_limited_and_centered_without_stretch() {
        let transform =
            CanvasTransform::new(viewport(900.0, 600.0), document(800.0, 1_200.0), 1.0).unwrap();
        let rect = transform.rendered_document_rect();
        close(transform.dip_scale(), 0.5);
        close(rect.left(), 260.0);
        close(rect.top(), 20.0);
        close(rect.size().width(), 400.0);
        close(rect.size().height(), 600.0);
    }

    #[test]
    fn fit_covers_square_very_wide_and_very_tall_documents() {
        for size in [
            document(500.0, 500.0),
            document(4_000.0, 200.0),
            document(200.0, 4_000.0),
        ] {
            let transform = CanvasTransform::new(viewport(800.0, 560.0), size, 1.0).unwrap();
            let rendered = transform.rendered_document_rect();
            assert!(rendered.size().width() <= 800.0 + 1.0e-9);
            assert!(rendered.size().height() <= 560.0 + 1.0e-9);
            close(
                rendered.size().width() / rendered.size().height(),
                size.width() / size.height(),
            );
        }
    }

    #[test]
    fn actual_pixels_map_one_document_pixel_to_one_physical_pixel_at_every_dpi() {
        for dpi in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let mut transform =
                CanvasTransform::new(viewport(800.0, 560.0), document(2_000.0, 1_000.0), dpi)
                    .unwrap();
            transform.set_actual_pixels();
            close(transform.dip_scale(), 1.0 / dpi);
            close(transform.physical_zoom(), 1.0);
        }
    }

    #[test]
    fn conversions_round_trip_for_fit_and_manual_zoom() {
        let mut transform =
            CanvasTransform::new(viewport(960.0, 640.0), document(1_920.0, 1_080.0), 1.5).unwrap();
        let document_point = DocumentPoint::new(321.25, 654.75).unwrap();
        for zoom in [None, Some(0.5), Some(1.0), Some(3.25)] {
            if let Some(zoom) = zoom {
                transform
                    .set_manual_zoom_around(zoom, point(430.0, 270.0))
                    .unwrap();
            } else {
                transform.set_fit();
            }
            let round_trip =
                transform.viewport_to_document(transform.document_to_viewport(document_point));
            close(round_trip.x(), document_point.x());
            close(round_trip.y(), document_point.y());
        }
    }

    #[test]
    fn pointer_anchor_is_preserved_when_zooming() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(2_000.0, 1_000.0), 1.25).unwrap();
        let anchor = point(250.0, 300.0);
        let before = transform.viewport_to_document(anchor);
        transform.set_manual_zoom_around(1.75, anchor).unwrap();
        let after = transform.viewport_to_document(anchor);
        close(after.x(), before.x());
        close(after.y(), before.y());
    }

    #[test]
    fn wheel_zoom_uses_windows_delta_and_preserves_pointer() {
        close(wheel_zoom_factor(120.0), 1.1);
        close(wheel_zoom_factor(-120.0), 1.0 / 1.1);
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(1_600.0, 900.0), 1.0).unwrap();
        // The vertical axis still fits at this zoom, so use its centered coordinate; anchoring an
        // overflowing axis is preserved while a fitting axis intentionally remains centered.
        let anchor = point(310.0, 300.0);
        let before = transform.viewport_to_document(anchor);
        transform.zoom_by_wheel(120.0, anchor).unwrap();
        let after = transform.viewport_to_document(anchor);
        close(after.x(), before.x());
        close(after.y(), before.y());
    }

    #[test]
    fn wheel_at_extreme_large_fit_never_reverses_zoom_in_direction() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(1.0, 1.0), 2.0).unwrap();
        let anchor = point(410.0, 300.0);
        let fit_zoom = transform.physical_zoom();
        assert!(fit_zoom > MAX_MANUAL_ZOOM);

        transform.zoom_by_wheel(120.0, anchor).unwrap();
        assert_eq!(transform.zoom(), CanvasZoom::Fit);
        close(transform.physical_zoom(), fit_zoom);

        transform.zoom_by_wheel(0.0, anchor).unwrap();
        assert_eq!(transform.zoom(), CanvasZoom::Fit);
        close(transform.physical_zoom(), fit_zoom);

        transform.zoom_by_wheel(-120.0, anchor).unwrap();
        assert_eq!(transform.zoom(), CanvasZoom::Manual(MAX_MANUAL_ZOOM));
        assert!(transform.physical_zoom() < fit_zoom);
    }

    #[test]
    fn wheel_at_extreme_small_fit_never_reverses_zoom_out_direction() {
        let mut transform = CanvasTransform::new(
            viewport(800.0, 560.0),
            document(1_000_000.0, 1_000_000.0),
            1.0,
        )
        .unwrap();
        let anchor = point(410.0, 300.0);
        let fit_zoom = transform.physical_zoom();
        assert!(fit_zoom < MIN_MANUAL_ZOOM);

        transform.zoom_by_wheel(-120.0, anchor).unwrap();
        assert_eq!(transform.zoom(), CanvasZoom::Fit);
        close(transform.physical_zoom(), fit_zoom);

        transform.zoom_by_wheel(120.0, anchor).unwrap();
        assert_eq!(transform.zoom(), CanvasZoom::Manual(MIN_MANUAL_ZOOM));
        assert!(transform.physical_zoom() > fit_zoom);
    }

    #[test]
    fn manual_zoom_and_center_survive_resize_when_not_clamped() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(4_000.0, 3_000.0), 1.5).unwrap();
        transform
            .set_manual_zoom_around(2.0, point(300.0, 220.0))
            .unwrap();
        transform
            .pan_by(DipDelta::new(-70.0, 35.0).unwrap())
            .unwrap();
        let center = transform.center_document_point();
        transform.set_viewport(viewport(960.0, 640.0)).unwrap();
        assert_eq!(transform.zoom(), CanvasZoom::Manual(2.0));
        close(transform.center_document_point().x(), center.x());
        close(transform.center_document_point().y(), center.y());
    }

    fn assert_center_anchor(transform: &CanvasTransform, center_before: DocumentPoint, case: &str) {
        let bounds = transform.scroll_bounds();
        let expected_x = center_before
            .x()
            .clamp(bounds.min_center_x, bounds.max_center_x);
        let expected_y = center_before
            .y()
            .clamp(bounds.min_center_y, bounds.max_center_y);
        let center = transform.viewport_to_document(transform.viewport().center());
        assert!(
            (center.x() - expected_x).abs() < 1.0e-9,
            "horizontal center anchor was not preserved within clamping for {case}"
        );
        assert!(
            (center.y() - expected_y).abs() < 1.0e-9,
            "vertical center anchor was not preserved within clamping for {case}"
        );
    }

    fn assert_finite_round_trip(
        transform: &CanvasTransform,
        document_size: DocumentSize,
        case: &str,
    ) {
        let sample =
            DocumentPoint::new(document_size.width() * 0.37, document_size.height() * 0.61)
                .unwrap();
        let mapped = transform.document_to_viewport(sample);
        assert!(mapped.x().is_finite() && mapped.y().is_finite(), "{case}");
        let round_trip = transform.viewport_to_document(mapped);
        assert!(
            round_trip.x().is_finite() && round_trip.y().is_finite(),
            "{case}"
        );
        assert!((round_trip.x() - sample.x()).abs() < 1.0e-9, "{case}");
        assert!((round_trip.y() - sample.y()).abs() < 1.0e-9, "{case}");
    }

    fn assert_pan_is_bounded(transform: &mut CanvasTransform, case: &str) {
        let bounds = transform.scroll_bounds();
        for (delta, expected_x, expected_y) in [
            ((-1.0e12, 1.0e12), bounds.max_center_x, bounds.min_center_y),
            ((1.0e12, -1.0e12), bounds.min_center_x, bounds.max_center_y),
        ] {
            transform
                .pan_by(DipDelta::new(delta.0, delta.1).unwrap())
                .unwrap();
            let center = transform.center_document_point();
            assert!(
                (bounds.min_center_x..=bounds.max_center_x).contains(&center.x()),
                "horizontal pan escaped bounds for {case}"
            );
            assert!(
                (bounds.min_center_y..=bounds.max_center_y).contains(&center.y()),
                "vertical pan escaped bounds for {case}"
            );
            close(center.x(), expected_x);
            close(center.y(), expected_y);
        }
    }

    fn assert_manual_resize_case(
        initial: (f64, f64),
        next: (f64, f64),
        dpi_scale: f64,
        shape: &str,
        document_size: DocumentSize,
    ) {
        let case = format!(
            "{}x{} -> {}x{}, {dpi_scale}x, {shape}",
            initial.0, initial.1, next.0, next.1
        );
        let mut transform =
            CanvasTransform::new(viewport(initial.0, initial.1), document_size, dpi_scale).unwrap();
        transform
            .set_manual_zoom_around(1.75, transform.viewport().center())
            .unwrap();
        transform
            .pan_by(DipDelta::new(-137.0, 83.0).unwrap())
            .unwrap();
        let zoom_before = transform.zoom();
        let center_before = transform.viewport_to_document(transform.viewport().center());

        transform.set_viewport(viewport(next.0, next.1)).unwrap();

        assert_eq!(transform.zoom(), zoom_before, "zoom changed for {case}");
        assert_center_anchor(&transform, center_before, &case);
        assert_finite_round_trip(&transform, document_size, &case);
        assert_pan_is_bounded(&mut transform, &case);
    }

    #[test]
    fn required_manual_resize_matrix_preserves_zoom_anchor_conversions_and_bounds() {
        let viewports = [
            (800.0, 560.0),
            (960.0, 640.0),
            (1_280.0, 720.0),
            (1_600.0, 900.0),
        ];
        let documents = [
            ("landscape", document(1_920.0, 1_080.0)),
            ("portrait", document(1_080.0, 1_920.0)),
            ("square", document(1_200.0, 1_200.0)),
            ("very-wide", document(8_000.0, 400.0)),
            ("very-tall", document(400.0, 8_000.0)),
        ];
        let mut cases = 0;

        for (index, &initial) in viewports.iter().enumerate() {
            let next = viewports[(index + 1) % viewports.len()];
            for dpi_scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
                for &(shape, document_size) in &documents {
                    assert_manual_resize_case(initial, next, dpi_scale, shape, document_size);
                    cases += 1;
                }
            }
        }

        assert_eq!(cases, 4 * 5 * 5);
    }

    #[test]
    fn fit_reflows_continuously_from_latest_viewport() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 600.0), document(1_600.0, 900.0), 1.0).unwrap();
        close(transform.dip_scale(), 0.5);
        transform.set_viewport(viewport(1_280.0, 720.0)).unwrap();
        close(transform.dip_scale(), 0.8);
        transform.set_viewport(viewport(960.0, 640.0)).unwrap();
        close(transform.dip_scale(), 0.6);
    }

    #[test]
    fn pan_is_bounded_and_non_overflowing_axes_remain_centered() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(2_000.0, 300.0), 1.0).unwrap();
        transform.set_actual_pixels();
        transform
            .pan_by(DipDelta::new(-100_000.0, 100_000.0).unwrap())
            .unwrap();
        let bounds = transform.scroll_bounds();
        close(transform.center_document_point().x(), bounds.max_center_x);
        close(transform.center_document_point().y(), 150.0);
        close(bounds.min_center_y, bounds.max_center_y);
        transform
            .pan_by(DipDelta::new(200_000.0, -200_000.0).unwrap())
            .unwrap();
        close(transform.center_document_point().x(), bounds.min_center_x);
        close(transform.center_document_point().y(), 150.0);
    }

    #[test]
    fn changing_dpi_preserves_manual_physical_zoom_and_center() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(3_000.0, 2_000.0), 1.0).unwrap();
        transform
            .set_manual_zoom_around(1.5, point(400.0, 300.0))
            .unwrap();
        let center = transform.center_document_point();
        transform.set_dpi_scale(2.0).unwrap();
        close(transform.physical_zoom(), 1.5);
        close(transform.dip_scale(), 0.75);
        close(transform.center_document_point().x(), center.x());
        close(transform.center_document_point().y(), center.y());
    }

    #[test]
    fn fit_pan_is_a_no_op_even_for_extreme_contain_scales() {
        for (viewport, document) in [
            (
                viewport(1.0, 1.0),
                document(1_000_000_000.0, 1_000_000_000.0),
            ),
            (viewport(1_000_000.0, 1_000_000.0), document(1.0, 1.0)),
        ] {
            let mut transform = CanvasTransform::new(viewport, document, 2.0).unwrap();
            let before = transform.clone();
            transform
                .pan_by(DipDelta::new(100_000.0, -100_000.0).unwrap())
                .unwrap();
            assert_eq!(transform, before);
            assert_eq!(transform.zoom(), CanvasZoom::Fit);
        }
    }

    #[test]
    fn atomic_viewport_and_dpi_transition_preserves_finally_valid_center() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(5_000.0, 5_000.0), 2.0).unwrap();
        transform.set_actual_pixels();
        transform
            .pan_by(DipDelta::new(750.0, 0.0).unwrap())
            .unwrap();
        close(transform.center_document_point().x(), 1_000.0);

        let mut sequential = transform.clone();
        sequential.set_viewport(viewport(1_600.0, 560.0)).unwrap();
        sequential.set_dpi_scale(1.0).unwrap();
        close(sequential.center_document_point().x(), 1_600.0);

        transform
            .set_viewport_and_dpi(viewport(1_600.0, 560.0), 1.0)
            .unwrap();
        close(transform.center_document_point().x(), 1_000.0);
        close(transform.scroll_bounds().min_center_x, 800.0);
    }

    #[test]
    fn atomic_viewport_and_dpi_update_validates_before_mutation() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(1_600.0, 900.0), 1.0).unwrap();
        let before = transform.clone();
        assert_eq!(
            transform.set_viewport_and_dpi(viewport(0.0, 560.0), 2.0),
            Err(CanvasTransformError::EmptyViewport)
        );
        assert_eq!(transform, before);
        assert_eq!(
            transform.set_viewport_and_dpi(viewport(1_280.0, 720.0), f64::NAN),
            Err(CanvasTransformError::InvalidDpiScale)
        );
        assert_eq!(transform, before);
    }

    #[test]
    fn visible_document_rect_tracks_manual_scroll() {
        let mut transform =
            CanvasTransform::new(viewport(800.0, 560.0), document(2_000.0, 1_000.0), 1.0).unwrap();
        transform.set_actual_pixels();
        let visible = transform.visible_document_rect();
        close(visible.size().width(), 800.0);
        close(visible.size().height(), 560.0);
        transform
            .pan_by(DipDelta::new(100_000.0, 100_000.0).unwrap())
            .unwrap();
        let visible = transform.visible_document_rect();
        close(visible.left(), 0.0);
        close(visible.top(), 0.0);
    }

    #[test]
    fn invalid_inputs_fail_without_mutating_a_valid_transform() {
        assert_eq!(
            CanvasTransform::new(viewport(0.0, 100.0), document(100.0, 100.0), 1.0).unwrap_err(),
            CanvasTransformError::EmptyViewport
        );
        assert_eq!(
            CanvasTransform::new(viewport(100.0, 100.0), document(0.0, 100.0), 1.0).unwrap_err(),
            CanvasTransformError::EmptyDocument
        );
        assert_eq!(
            CanvasTransform::new(viewport(100.0, 100.0), document(100.0, 100.0), 0.0).unwrap_err(),
            CanvasTransformError::InvalidDpiScale
        );
        let mut transform =
            CanvasTransform::new(viewport(100.0, 100.0), document(100.0, 100.0), 1.0).unwrap();
        let before = transform.clone();
        assert_eq!(
            transform.set_manual_zoom_around(f64::NAN, point(20.0, 20.0)),
            Err(CanvasTransformError::InvalidManualZoom)
        );
        assert_eq!(
            transform.zoom_by_wheel(f64::INFINITY, point(20.0, 20.0)),
            Err(CanvasTransformError::NonFiniteWheelDelta)
        );
        assert_eq!(transform, before);
    }
}
