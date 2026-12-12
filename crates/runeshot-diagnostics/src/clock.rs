use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::{DiagnosticEvent, DiagnosticEventKind};

pub trait MonotonicClock {
    fn elapsed(&self) -> Duration;
}

#[derive(Clone, Debug)]
pub struct SystemClock {
    started: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl MonotonicClock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum MarkerError {
    #[error("elapsed monotonic time exceeds u64 nanoseconds")]
    DurationOverflow,
    #[error("event occurrence exceeds u32")]
    OccurrenceOverflow,
}

#[derive(Debug)]
pub struct MarkerTimeline<C> {
    clock: C,
    occurrences: BTreeMap<DiagnosticEventKind, u32>,
    events: Vec<DiagnosticEvent>,
}

impl<C: MonotonicClock> MarkerTimeline<C> {
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            occurrences: BTreeMap::new(),
            events: Vec::new(),
        }
    }

    pub fn mark(&mut self, kind: DiagnosticEventKind) -> Result<DiagnosticEvent, MarkerError> {
        let elapsed_ns = u64::try_from(self.clock.elapsed().as_nanos())
            .map_err(|_| MarkerError::DurationOverflow)?;
        let occurrence = self.occurrences.entry(kind).or_insert(0);
        *occurrence = occurrence
            .checked_add(1)
            .ok_or(MarkerError::OccurrenceOverflow)?;
        let event = DiagnosticEvent {
            kind,
            occurrence: *occurrence,
            elapsed_ns,
        };
        self.events.push(event.clone());
        Ok(event)
    }

    pub fn events(&self) -> &[DiagnosticEvent] {
        &self.events
    }

    pub fn into_events(self) -> Vec<DiagnosticEvent> {
        self.events
    }
}
