use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    CapturedPixels,
    DocumentBackground,
    PresentationPixels,
    RuneAtlas,
    GpuTexture,
    FlattenBuffer,
    ClipboardBuffer,
    EncodedOutput,
    EncoderSurface,
    AudioBuffer,
    Thumbnail,
    History,
    Other,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceUsage {
    pub current_bytes: u64,
    pub peak_bytes: u64,
    pub current_items: u64,
    pub peak_items: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceSnapshot {
    pub by_kind: BTreeMap<ResourceKind, ResourceUsage>,
    pub current_bytes: u64,
    pub peak_bytes: u64,
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum ResourceError {
    #[error("resource accounting overflow")]
    Overflow,
    #[error("resource release exceeds currently owned bytes or items")]
    Underflow,
}

#[derive(Debug, Default)]
pub struct ResourceLedger {
    by_kind: BTreeMap<ResourceKind, ResourceUsage>,
    peak_bytes: u64,
}

impl ResourceLedger {
    pub fn acquire(
        &mut self,
        kind: ResourceKind,
        bytes: u64,
        items: u64,
    ) -> Result<(), ResourceError> {
        let current_total = self.current_bytes()?;
        let mut next = self.by_kind.get(&kind).copied().unwrap_or_default();
        next.current_bytes = next
            .current_bytes
            .checked_add(bytes)
            .ok_or(ResourceError::Overflow)?;
        next.current_items = next
            .current_items
            .checked_add(items)
            .ok_or(ResourceError::Overflow)?;
        next.peak_bytes = next.peak_bytes.max(next.current_bytes);
        next.peak_items = next.peak_items.max(next.current_items);
        let next_total = current_total
            .checked_add(bytes)
            .ok_or(ResourceError::Overflow)?;
        self.by_kind.insert(kind, next);
        self.peak_bytes = self.peak_bytes.max(next_total);
        Ok(())
    }

    pub fn release(
        &mut self,
        kind: ResourceKind,
        bytes: u64,
        items: u64,
    ) -> Result<(), ResourceError> {
        let mut next = self.by_kind.get(&kind).copied().unwrap_or_default();
        next.current_bytes = next
            .current_bytes
            .checked_sub(bytes)
            .ok_or(ResourceError::Underflow)?;
        next.current_items = next
            .current_items
            .checked_sub(items)
            .ok_or(ResourceError::Underflow)?;
        self.by_kind.insert(kind, next);
        Ok(())
    }

    pub fn snapshot(&self) -> Result<ResourceSnapshot, ResourceError> {
        Ok(ResourceSnapshot {
            by_kind: self.by_kind.clone(),
            current_bytes: self.current_bytes()?,
            peak_bytes: self.peak_bytes,
        })
    }

    fn current_bytes(&self) -> Result<u64, ResourceError> {
        self.by_kind.values().try_fold(0_u64, |total, usage| {
            total
                .checked_add(usage.current_bytes)
                .ok_or(ResourceError::Overflow)
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub capacity: u32,
    pub current: u32,
    pub high_watermark: u32,
    pub dropped: u64,
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum QueueError {
    #[error("queue capacity must be greater than zero")]
    ZeroCapacity,
    #[error("queue length exceeds configured capacity")]
    CapacityExceeded,
    #[error("cannot remove an item from an empty queue")]
    Empty,
    #[error("dropped-frame counter overflow")]
    DropCounterOverflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueTracker {
    snapshot: QueueSnapshot,
}

impl QueueTracker {
    pub fn new(capacity: u32) -> Result<Self, QueueError> {
        if capacity == 0 {
            return Err(QueueError::ZeroCapacity);
        }
        Ok(Self {
            snapshot: QueueSnapshot {
                capacity,
                ..QueueSnapshot::default()
            },
        })
    }

    pub fn push(&mut self) -> Result<(), QueueError> {
        let current = self
            .snapshot
            .current
            .checked_add(1)
            .ok_or(QueueError::CapacityExceeded)?;
        if current > self.snapshot.capacity {
            return Err(QueueError::CapacityExceeded);
        }
        self.snapshot.current = current;
        self.snapshot.high_watermark = self.snapshot.high_watermark.max(current);
        Ok(())
    }

    pub fn pop(&mut self) -> Result<(), QueueError> {
        self.snapshot.current = self
            .snapshot
            .current
            .checked_sub(1)
            .ok_or(QueueError::Empty)?;
        Ok(())
    }

    pub fn drop_item(&mut self) -> Result<(), QueueError> {
        self.snapshot.dropped = self
            .snapshot
            .dropped
            .checked_add(1)
            .ok_or(QueueError::DropCounterOverflow)?;
        Ok(())
    }

    pub const fn snapshot(&self) -> QueueSnapshot {
        self.snapshot
    }
}
