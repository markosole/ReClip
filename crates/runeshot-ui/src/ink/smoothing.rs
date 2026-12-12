use std::ops::Range;

use runeshot_domain::DocumentPoint;
use runeshot_editor::StrokeSample;

/// Average short pointer moves over distance before rounding the resulting bends.
/// The trailing segment always joins the settled path directly to the raw pointer.
#[derive(Debug)]
pub(super) struct PenSmoothing {
    strength: f64,
    group_span: f64,
    previous_anchor: Option<StrokeSample>,
    anchor: Option<StrokeSample>,
    group: SampleGroup,
}

#[derive(Debug, Default)]
struct SampleGroup {
    length: f64,
    weighted_x: f64,
    weighted_y: f64,
}

type TipSegment = (DocumentPoint, DocumentPoint);

impl PenSmoothing {
    pub(super) fn new(percent: u8, physical_zoom: f64) -> Option<Self> {
        let strength = f64::from(percent) / 100.0;
        (percent > 0).then_some(Self {
            strength,
            // The pointer is quantized in display pixels. Cap the span in image
            // pixels to retain fine detail when drawing on a zoomed-out image.
            group_span: (8.0 / physical_zoom).min(6.0) * strength,
            previous_anchor: None,
            anchor: None,
            group: SampleGroup::default(),
        })
    }

    pub(super) fn append(
        &mut self,
        samples: &mut Vec<StrokeSample>,
        raw: StrokeSample,
    ) -> (Range<usize>, Option<TipSegment>) {
        let Some(last) = samples.last().copied() else {
            self.anchor = Some(raw);
            samples.push(raw);
            return (0..1, None);
        };
        if samples.len() > 1 {
            samples.pop();
        }
        let settled_len = samples.len();
        let (a, b) = (last.position(), raw.position());
        let distance = (b.x() - a.x()).hypot(b.y() - a.y());
        if distance >= self.group_span {
            // Sparse input can describe a real turn at either end of the gap.
            self.add_anchor(last, samples);
            self.add_anchor(raw, samples);
            self.group = SampleGroup::default();
        } else {
            // Integrate along each segment so bursts of densely spaced events
            // do not pull the center towards the slower end of the group.
            self.group.length += distance;
            self.group.weighted_x += a.x().midpoint(b.x()) * distance;
            self.group.weighted_y += a.y().midpoint(b.y()) * distance;
            if self.group.length >= self.group_span {
                let center = DocumentPoint::new(
                    self.group.weighted_x / self.group.length,
                    self.group.weighted_y / self.group.length,
                )
                .expect("finite pointer group center");
                let averaged = StrokeSample::new(
                    center,
                    raw.pressure(),
                    raw.tilt_x_degrees(),
                    raw.tilt_y_degrees(),
                    raw.elapsed_micros(),
                )
                .expect("valid pointer attributes");
                self.add_anchor(averaged, samples);
                self.group = SampleGroup::default();
            }
        }
        let settled = if samples.len() == settled_len {
            0..0
        } else {
            settled_len - 1..samples.len()
        };
        let end = samples.last().expect("stroke start is retained").position();
        samples.push(raw);
        (settled, Some((end, b)))
    }

    fn add_anchor(&mut self, next: StrokeSample, settled: &mut Vec<StrokeSample>) {
        let current = self.anchor.expect("stroke has a first anchor");
        if current.position() == next.position() {
            return;
        }
        if let Some(previous) = self.previous_anchor {
            current
                .append_ink_corner(previous, next, self.strength, settled)
                .expect("finite anchors and valid smoothing strength");
        }
        self.previous_anchor = Some(current);
        self.anchor = Some(next);
    }
}
