use thiserror::Error;

use crate::DurationPercentiles;

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum PercentileError {
    #[error("at least one duration sample is required")]
    Empty,
    #[error("sample count exceeds u32")]
    SampleCountOverflow,
}

pub fn duration_percentiles(samples_ns: &[u64]) -> Result<DurationPercentiles, PercentileError> {
    if samples_ns.is_empty() {
        return Err(PercentileError::Empty);
    }
    let sample_count =
        u32::try_from(samples_ns.len()).map_err(|_| PercentileError::SampleCountOverflow)?;
    let mut sorted = samples_ns.to_vec();
    sorted.sort_unstable();
    let percentile = |numerator: usize, denominator: usize| {
        let rank = sorted
            .len()
            .saturating_mul(numerator)
            .saturating_add(denominator - 1)
            / denominator;
        sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
    };
    Ok(DurationPercentiles {
        samples: sample_count,
        min_ns: sorted[0],
        p50_ns: percentile(50, 100),
        p95_ns: percentile(95, 100),
        p99_ns: percentile(99, 100),
        max_ns: sorted[sorted.len() - 1],
    })
}
