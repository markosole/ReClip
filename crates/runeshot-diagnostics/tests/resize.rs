use runeshot_diagnostics::{
    DipSizeMilli, PhysicalSize, RESIZE_TRACE_MAX_MARKERS, ResizeBoundary, ResizeExtent,
    ResizeMarker, ResizeMarkerKind, ResizeOutcome, ResizeStage, ResizeTrace, ScaleMilli,
};

fn physical(width: u32, height: u32) -> PhysicalSize {
    PhysicalSize::new(width, height).unwrap()
}

fn scale(value: u32) -> ScaleMilli {
    ScaleMilli::new(value).unwrap()
}

fn marker(resize_id: u64, elapsed_ns: u64, kind: ResizeMarkerKind) -> ResizeMarker {
    ResizeMarker {
        resize_id,
        elapsed_ns,
        kind,
    }
}

fn record_matching(trace: &mut ResizeTrace, resize_id: u64, start_ns: u64, size: PhysicalSize) {
    let dpi = scale(1_500);
    let dip = DipSizeMilli::from_physical(size, dpi);
    for (offset, kind) in [
        ResizeMarkerKind::NativeClient { size },
        ResizeMarkerKind::DpiScale { scale: dpi },
        ResizeMarkerKind::DrawableConfigured { size },
        ResizeMarkerKind::RuneViewport { size: dip },
        ResizeMarkerKind::LayoutRoot { size: dip },
        ResizeMarkerKind::RenderStarted,
        ResizeMarkerKind::RenderFinished,
        ResizeMarkerKind::PresentCompleted { size },
    ]
    .into_iter()
    .enumerate()
    {
        assert!(trace.record(marker(
            resize_id,
            start_ns + u64::try_from(offset).unwrap() * 1_000_000,
            kind,
        )));
    }
}

#[test]
fn deterministic_size_sequence_matches_every_boundary_and_latency() {
    let mut trace = ResizeTrace::with_capacity(64);
    for (index, size) in [
        physical(1_600, 900),
        physical(1_280, 720),
        physical(960, 640),
        physical(1_280, 720),
        physical(1_600, 900),
    ]
    .into_iter()
    .enumerate()
    {
        let resize_id = u64::try_from(index + 1).unwrap();
        record_matching(&mut trace, resize_id, resize_id * 20_000_000, size);
    }

    let audits = trace.audits();
    assert_eq!(audits.len(), 5);
    assert!(
        audits
            .iter()
            .all(|audit| audit.outcome == ResizeOutcome::Matched)
    );
    assert_eq!(trace.matching_present_latencies_ns(), vec![7_000_000; 5]);
}

#[test]
fn audit_identifies_the_first_stale_boundary() {
    let mut trace = ResizeTrace::with_capacity(16);
    let old = physical(960, 640);
    let latest = physical(1_600, 900);
    let dpi = scale(1_000);
    let old_dip = DipSizeMilli::from_physical(old, dpi);
    for (elapsed_ns, kind) in [
        ResizeMarkerKind::NativeClient { size: latest },
        ResizeMarkerKind::DpiScale { scale: dpi },
        ResizeMarkerKind::DrawableConfigured { size: old },
        ResizeMarkerKind::RuneViewport { size: old_dip },
        ResizeMarkerKind::LayoutRoot { size: old_dip },
        ResizeMarkerKind::RenderStarted,
        ResizeMarkerKind::RenderFinished,
        ResizeMarkerKind::PresentCompleted { size: old },
    ]
    .into_iter()
    .enumerate()
    {
        trace.record(marker(9, u64::try_from(elapsed_ns).unwrap(), kind));
    }

    assert_eq!(
        trace.audits()[0].outcome,
        ResizeOutcome::Stale {
            boundary: ResizeBoundary::Drawable,
            expected: ResizeExtent::PhysicalPixels { size: latest },
            actual: ResizeExtent::PhysicalPixels { size: old },
        }
    );
}

#[test]
fn a_matching_layout_without_present_is_reported_incomplete() {
    let mut trace = ResizeTrace::with_capacity(16);
    let size = physical(1_280, 720);
    let dpi = scale(2_000);
    let dip = DipSizeMilli::from_physical(size, dpi);
    for (elapsed_ns, kind) in [
        ResizeMarkerKind::NativeClient { size },
        ResizeMarkerKind::DpiScale { scale: dpi },
        ResizeMarkerKind::DrawableConfigured { size },
        ResizeMarkerKind::RuneViewport { size: dip },
        ResizeMarkerKind::LayoutRoot { size: dip },
        ResizeMarkerKind::RenderStarted,
        ResizeMarkerKind::RenderFinished,
    ]
    .into_iter()
    .enumerate()
    {
        trace.record(marker(4, u64::try_from(elapsed_ns).unwrap(), kind));
    }

    assert_eq!(
        trace.audits()[0].outcome,
        ResizeOutcome::Incomplete {
            missing: ResizeStage::PresentCompleted,
        }
    );
}

#[test]
fn superseded_work_is_explicit_and_not_counted_as_latency() {
    let mut trace = ResizeTrace::with_capacity(16);
    let size = physical(1_280, 720);
    trace.record(marker(2, 10, ResizeMarkerKind::NativeClient { size }));
    trace.record(marker(
        2,
        11,
        ResizeMarkerKind::Superseded { newer_resize_id: 3 },
    ));

    assert_eq!(
        trace.audits()[0].outcome,
        ResizeOutcome::Superseded { newer_resize_id: 3 }
    );
    assert_eq!(trace.matching_present_latencies_ns(), Vec::<u64>::new());
}

#[test]
fn trace_is_disabled_by_default_and_bounded_when_enabled() {
    let size = physical(800, 560);
    let mut disabled = ResizeTrace::default();
    assert!(!disabled.record(marker(1, 0, ResizeMarkerKind::NativeClient { size },)));
    assert_eq!(disabled.snapshot().markers, Vec::<ResizeMarker>::new());

    let mut bounded = ResizeTrace::with_capacity(2);
    for resize_id in 1..=3 {
        bounded.record(marker(
            resize_id,
            resize_id,
            ResizeMarkerKind::NativeClient { size },
        ));
    }
    let snapshot = bounded.snapshot();
    assert_eq!(snapshot.capacity, 2);
    assert_eq!(snapshot.dropped_markers, 1);
    assert_eq!(
        snapshot
            .markers
            .iter()
            .map(|marker| marker.resize_id)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
}

#[test]
fn fixed_point_dip_conversion_covers_fractional_scales() {
    let size = physical(1_601, 901);
    assert_eq!(
        DipSizeMilli::from_physical(size, scale(1_250)),
        DipSizeMilli::new(1_280_800, 720_800).unwrap()
    );
    assert_eq!(
        DipSizeMilli::from_physical(size, scale(1_750)),
        DipSizeMilli::new(914_857, 514_857).unwrap()
    );
}

#[test]
fn validated_resize_values_reject_zero_during_deserialization() {
    for json in [r#"{"width":0,"height":560}"#, r#"{"width":800,"height":0}"#] {
        assert!(serde_json::from_str::<PhysicalSize>(json).is_err());
    }
    assert!(serde_json::from_str::<ScaleMilli>("0").is_err());
    for json in [
        r#"{"width":0,"height":560000}"#,
        r#"{"width":800000,"height":0}"#,
    ] {
        assert!(serde_json::from_str::<DipSizeMilli>(json).is_err());
    }

    let size = physical(1_600, 900);
    let encoded = serde_json::to_string(&size).unwrap();
    assert_eq!(
        serde_json::from_str::<PhysicalSize>(&encoded).unwrap(),
        size
    );
    let dpi = scale(1_750);
    let encoded = serde_json::to_string(&dpi).unwrap();
    assert_eq!(serde_json::from_str::<ScaleMilli>(&encoded).unwrap(), dpi);
    let dip = DipSizeMilli::from_physical(size, dpi);
    let encoded = serde_json::to_string(&dip).unwrap();
    assert_eq!(serde_json::from_str::<DipSizeMilli>(&encoded).unwrap(), dip);
}

#[test]
fn requested_trace_capacity_is_clamped_to_the_hard_limit() {
    let trace = ResizeTrace::with_capacity(usize::MAX);
    assert_eq!(trace.snapshot().capacity, RESIZE_TRACE_MAX_MARKERS);
}
