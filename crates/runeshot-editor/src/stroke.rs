//! Pressure-aware stroke samples and deterministic geometry processing.

use runeshot_domain::{DocumentPoint, GeometryError};
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Error)]
pub enum StrokeError {
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error("pressure must be finite and between zero and one")]
    InvalidPressure,
    #[error("tilt must be finite and between -90 and 90 degrees")]
    InvalidTilt,
    #[error("stroke processing amount must be finite and within its supported range")]
    InvalidProcessingAmount,
}

/// One raw pointer sample. Pressure and tilt are retained even when positions are processed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct StrokeSample {
    position: DocumentPoint,
    pressure: f32,
    tilt_x_degrees: f32,
    tilt_y_degrees: f32,
    elapsed_micros: u64,
}

impl StrokeSample {
    #[allow(clippy::similar_names)]
    pub fn new(
        position: DocumentPoint,
        pressure: f32,
        tilt_x_degrees: f32,
        tilt_y_degrees: f32,
        elapsed_micros: u64,
    ) -> Result<Self, StrokeError> {
        if !pressure.is_finite() || !(0.0..=1.0).contains(&pressure) {
            return Err(StrokeError::InvalidPressure);
        }
        if !valid_tilt(tilt_x_degrees) || !valid_tilt(tilt_y_degrees) {
            return Err(StrokeError::InvalidTilt);
        }
        Ok(Self {
            position,
            pressure,
            tilt_x_degrees,
            tilt_y_degrees,
            elapsed_micros,
        })
    }

    pub const fn position(self) -> DocumentPoint {
        self.position
    }

    pub const fn pressure(self) -> f32 {
        self.pressure
    }

    pub const fn tilt_x_degrees(self) -> f32 {
        self.tilt_x_degrees
    }

    pub const fn tilt_y_degrees(self) -> f32 {
        self.tilt_y_degrees
    }

    pub const fn elapsed_micros(self) -> u64 {
        self.elapsed_micros
    }

    fn with_position(self, position: DocumentPoint) -> Self {
        Self { position, ..self }
    }

    /// Three-point weighted mean with the original sample's timing and stylus attributes.
    /// The same operation supports streaming input with one sample of lookahead and batch edits.
    pub fn smoothed_between(
        self,
        previous: Self,
        next: Self,
        strength: f64,
    ) -> Result<Self, StrokeError> {
        if !(0.0..=1.0).contains(&strength) {
            return Err(StrokeError::InvalidProcessingAmount);
        }
        let axis = |before: f64, current: f64, after: f64| {
            let filtered = before.midpoint(after).midpoint(current);
            (filtered - current).mul_add(strength, current)
        };
        let pt = DocumentPoint::new(
            axis(previous.position.x(), self.position.x(), next.position.x()),
            axis(previous.position.y(), self.position.y(), next.position.y()),
        )?;
        Ok(self.with_position(pt))
    }

    /// Live handwriting can receive widely spaced events. Bound the displacement so a
    /// dropped intermediate event cannot pull an intentional corner across the image.
    pub fn smoothed_ink_tip(
        self,
        previous: Self,
        next: Self,
        strength: f64,
    ) -> Result<Self, StrokeError> {
        let filtered = self.smoothed_between(previous, next, strength)?;
        let dx = filtered.position.x() - self.position.x();
        let dy = filtered.position.y() - self.position.y();
        let distance = dx.hypot(dy);
        let limit = 4.0 * strength;
        if distance <= limit {
            return Ok(filtered);
        }
        let ratio = limit / distance;
        let bounded = DocumentPoint::new(
            dx.mul_add(ratio, self.position.x()),
            dy.mul_add(ratio, self.position.y()),
        )?;
        Ok(self.with_position(bounded))
    }

    /// Round a handwriting corner in image space. The entry and exit lie on
    /// its original edges so adjoining line segments meet the quadratic at a
    /// shared tangent. The raw final pointer is handled by the caller.
    pub fn append_ink_corner(
        self,
        previous: Self,
        next: Self,
        strength: f64,
        samples: &mut Vec<Self>,
    ) -> Result<(), StrokeError> {
        if !(0.0..=1.0).contains(&strength) {
            return Err(StrokeError::InvalidProcessingAmount);
        }
        let center = self.position;
        let offset = |p: DocumentPoint| (p.x() - center.x(), p.y() - center.y());
        let (ax, ay) = offset(previous.position);
        let (bx, by) = offset(next.position);
        let (incoming, outgoing) = (ax.hypot(ay), bx.hypot(by));
        let trim = (0.45 * incoming.min(outgoing)).min(16.0) * strength;
        if trim == 0.0 {
            samples.push(self);
            return Ok(());
        }
        let (ax, ay) = (ax * (trim / incoming), ay * (trim / incoming));
        let (bx, by) = (bx * (trim / outgoing), by * (trim / outgoing));
        // For a quadratic the maximum chord deviation falls by 4 per bisection.
        let deviation = (ax + bx).hypot(ay + by) * 0.25;
        if deviation <= 0.125 {
            samples.push(self.with_position(DocumentPoint::new(
                (ax + bx).mul_add(0.25, center.x()),
                (ay + by).mul_add(0.25, center.y()),
            )?));
            return Ok(());
        }
        let mut segments = 2;
        while deviation / f64::from(segments * segments) > 0.125 {
            segments *= 2;
        }
        for index in 0..=segments {
            let t = f64::from(index) / f64::from(segments);
            let start = (1.0 - t).powi(2);
            let end = t * t;
            let position = DocumentPoint::new(
                ax.mul_add(start, bx.mul_add(end, center.x())),
                ay.mul_add(start, by.mul_add(end, center.y())),
            )?;
            samples.push(self.with_position(position));
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for StrokeSample {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = StrokeSampleWire::deserialize(deserializer)?;
        Self::new(
            wire.position,
            wire.pressure,
            wire.tilt_x_degrees,
            wire.tilt_y_degrees,
            wire.elapsed_micros,
        )
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
struct StrokeSampleWire {
    position: DocumentPoint,
    pressure: f32,
    tilt_x_degrees: f32,
    tilt_y_degrees: f32,
    elapsed_micros: u64,
}

/// Smooths positions with a three-sample weighted filter while retaining every sample's
/// pressure, tilt and timestamp. Endpoints never move.
pub fn smooth_samples(
    samples: &[StrokeSample],
    strength: f64,
) -> Result<Vec<StrokeSample>, StrokeError> {
    if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
        return Err(StrokeError::InvalidProcessingAmount);
    }
    if samples.len() < 3 || strength == 0.0 {
        return Ok(samples.to_vec());
    }

    let mut smoothed = Vec::with_capacity(samples.len());
    smoothed.push(samples[0]);
    for window in samples.windows(3) {
        smoothed.push(window[1].smoothed_between(window[0], window[2], strength)?);
    }
    smoothed.push(
        *samples
            .last()
            .expect("three or more samples have a last sample"),
    );
    Ok(smoothed)
}

/// Ramer-Douglas-Peucker simplification. Returned samples are original samples, so pressure,
/// tilt and timestamps at every retained point remain exact.
pub fn simplify_samples(
    samples: &[StrokeSample],
    tolerance: f64,
) -> Result<Vec<StrokeSample>, StrokeError> {
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err(StrokeError::InvalidProcessingAmount);
    }
    if samples.len() <= 2 || tolerance == 0.0 {
        return Ok(samples.to_vec());
    }

    let mut keep = vec![false; samples.len()];
    keep[0] = true;
    keep[samples.len() - 1] = true;
    simplify_range(
        samples,
        0,
        samples.len() - 1,
        tolerance * tolerance,
        &mut keep,
    );
    Ok(samples
        .iter()
        .zip(keep)
        .filter_map(|(sample, keep)| keep.then_some(*sample))
        .collect())
}

fn simplify_range(
    samples: &[StrokeSample],
    start: usize,
    end: usize,
    tolerance_squared: f64,
    keep: &mut [bool],
) {
    if end <= start + 1 {
        return;
    }
    let a = samples[start].position();
    let b = samples[end].position();
    let mut farthest = None;
    let mut maximum = 0.0;
    for (offset, sample) in samples[start + 1..end].iter().enumerate() {
        let distance = point_segment_distance_squared(sample.position(), a, b);
        if distance > maximum {
            maximum = distance;
            farthest = Some(start + 1 + offset);
        }
    }
    if maximum > tolerance_squared
        && let Some(index) = farthest
    {
        keep[index] = true;
        simplify_range(samples, start, index, tolerance_squared, keep);
        simplify_range(samples, index, end, tolerance_squared, keep);
    }
}

pub(crate) fn point_segment_distance_squared(
    point: DocumentPoint,
    a: DocumentPoint,
    b: DocumentPoint,
) -> f64 {
    let dx = b.x() - a.x();
    let dy = b.y() - a.y();
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f64::EPSILON {
        return squared_distance(point, a);
    }
    let projection =
        (((point.x() - a.x()) * dx + (point.y() - a.y()) * dy) / length_squared).clamp(0.0, 1.0);
    let nearest = DocumentPoint::new(a.x() + projection * dx, a.y() + projection * dy)
        .expect("finite samples produce a finite projection");
    squared_distance(point, nearest)
}

fn squared_distance(a: DocumentPoint, b: DocumentPoint) -> f64 {
    let dx = a.x() - b.x();
    let dy = a.y() - b.y();
    dx * dx + dy * dy
}

fn valid_tilt(value: f32) -> bool {
    value.is_finite() && (-90.0..=90.0).contains(&value)
}
