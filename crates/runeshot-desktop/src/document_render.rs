//! Bounded, host-driven document rendering.
//!
//! This queue owns no thread, timer, cache, or idle loop. The desktop broker explicitly calls
//! [`DocumentRenderQueue::process_next`] when it is ready to flatten one immutable snapshot.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::mpsc;

use runeshot_app::{DocumentOperationToken, DocumentRenderSnapshot};
use runeshot_domain::DocumentId;
use runeshot_export::{FlattenError, FlattenOutput, flatten_canvas};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RenderPurpose {
    Preview,
    Copy,
    Save,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderQueueLimits {
    max_items: usize,
    max_semantic_bytes: usize,
}

impl RenderQueueLimits {
    pub const fn new(
        max_items: usize,
        max_semantic_bytes: usize,
    ) -> Result<Self, RenderQueueError> {
        if max_items == 0 {
            return Err(RenderQueueError::ZeroItemLimit);
        }
        if max_semantic_bytes == 0 {
            return Err(RenderQueueError::ZeroSemanticByteLimit);
        }
        Ok(Self {
            max_items,
            max_semantic_bytes,
        })
    }

    #[must_use]
    pub const fn max_items(self) -> usize {
        self.max_items
    }

    #[must_use]
    pub const fn max_semantic_bytes(self) -> usize {
        self.max_semantic_bytes
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RenderQueueMetrics {
    pub queued_items: usize,
    pub queued_semantic_bytes: usize,
    pub item_high_water: usize,
    pub semantic_byte_high_water: usize,
    pub superseded: u64,
    pub rejected: u64,
    pub processed: u64,
    pub cancelled: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderEnqueueOutcome {
    Queued { superseded_previews: usize },
    Superseded,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CancelledRenderWork {
    pub items: usize,
    pub semantic_bytes: usize,
}

#[derive(Debug, Error)]
pub enum RenderQueueError {
    #[error("render queue item limit must be non-zero")]
    ZeroItemLimit,
    #[error("render queue semantic byte limit must be non-zero")]
    ZeroSemanticByteLimit,
    #[error("could not measure a semantic document snapshot: {0}")]
    SnapshotEncoding(serde_json::Error),
    #[error(
        "render queue is busy for {purpose:?}: requested {requested_semantic_bytes} semantic bytes with {queued_items} items and {queued_semantic_bytes} semantic bytes queued"
    )]
    Busy {
        purpose: RenderPurpose,
        requested_semantic_bytes: usize,
        queued_items: usize,
        queued_semantic_bytes: usize,
    },
}

#[derive(Debug)]
pub struct DocumentRenderResult {
    token: DocumentOperationToken,
    purpose: RenderPurpose,
    output: Result<FlattenOutput, FlattenError>,
}

impl DocumentRenderResult {
    #[cfg(test)]
    pub(crate) fn with_notice(mut self, notice: runeshot_export::RenderNotice) -> Self {
        self.output
            .as_mut()
            .expect("fixture must render")
            .notices
            .push(notice);
        self
    }

    #[must_use]
    pub const fn token(&self) -> DocumentOperationToken {
        self.token
    }

    #[must_use]
    pub const fn purpose(&self) -> RenderPurpose {
        self.purpose
    }

    #[must_use]
    pub const fn output(&self) -> &Result<FlattenOutput, FlattenError> {
        &self.output
    }

    pub fn into_output(self) -> Result<FlattenOutput, FlattenError> {
        self.output
    }
}

#[derive(Debug)]
struct QueuedRender {
    snapshot: DocumentRenderSnapshot,
    purpose: RenderPurpose,
    semantic_bytes: usize,
}

impl QueuedRender {
    fn render(self) -> DocumentRenderResult {
        DocumentRenderResult {
            token: self.snapshot.token(),
            purpose: self.purpose,
            output: flatten_canvas(
                self.snapshot.background().surface(),
                self.snapshot.document(),
                if self.purpose == RenderPurpose::Preview {
                    None
                } else {
                    self.snapshot.canvas_fill()
                },
            ),
        }
    }
}

/// Runs at most one flatten at a time. The broker keeps the bounded pending queue and can
/// cancel or supersede waiting previews while a previous generation is being rasterized.
pub(crate) struct DocumentRasterWorker {
    jobs: mpsc::Sender<QueuedRender>,
    results: mpsc::Receiver<DocumentRenderResult>,
    active: bool,
}

impl DocumentRasterWorker {
    pub(crate) fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (jobs, pending) = mpsc::channel::<QueuedRender>();
        let (completed, results) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("runeshot-raster".into())
            .spawn(move || {
                for job in pending {
                    if completed.send(job.render()).is_err() {
                        break;
                    }
                    wake();
                }
            });
        if let Err(error) = started {
            eprintln!("ReClip raster worker could not start: {error}");
        }
        Self {
            jobs,
            results,
            active: false,
        }
    }

    pub(crate) fn poll(&mut self, queue: &mut DocumentRenderQueue) -> Option<DocumentRenderResult> {
        match self.results.try_recv() {
            Ok(result) => {
                self.active = false;
                return Some(result);
            }
            Err(mpsc::TryRecvError::Empty) if self.active => return None,
            Err(_) => {}
        }
        let job = queue.take_next()?;
        match self.jobs.send(job) {
            Ok(()) => {
                self.active = true;
                None
            }
            // Keep running even when the OS could not create the worker.
            Err(disconnected) => Some(disconnected.0.render()),
        }
    }
}

#[derive(Debug)]
pub struct DocumentRenderQueue {
    limits: RenderQueueLimits,
    queued: VecDeque<QueuedRender>,
    metrics: RenderQueueMetrics,
}

impl DocumentRenderQueue {
    #[must_use]
    pub const fn new(limits: RenderQueueLimits) -> Self {
        Self {
            limits,
            queued: VecDeque::new(),
            metrics: RenderQueueMetrics {
                queued_items: 0,
                queued_semantic_bytes: 0,
                item_high_water: 0,
                semantic_byte_high_water: 0,
                superseded: 0,
                rejected: 0,
                processed: 0,
                cancelled: 0,
            },
        }
    }

    #[must_use]
    pub const fn limits(&self) -> RenderQueueLimits {
        self.limits
    }

    #[must_use]
    pub const fn metrics(&self) -> RenderQueueMetrics {
        self.metrics
    }

    pub fn enqueue(
        &mut self,
        snapshot: DocumentRenderSnapshot,
        purpose: RenderPurpose,
    ) -> Result<RenderEnqueueOutcome, RenderQueueError> {
        let semantic_bytes = match snapshot_semantic_bytes(&snapshot) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.metrics.rejected = self.metrics.rejected.saturating_add(1);
                return Err(error);
            }
        };
        if purpose == RenderPurpose::Preview {
            self.enqueue_preview(snapshot, semantic_bytes)
        } else if self.fits(1, semantic_bytes) {
            self.push(QueuedRender {
                snapshot,
                purpose,
                semantic_bytes,
            });
            Ok(RenderEnqueueOutcome::Queued {
                superseded_previews: 0,
            })
        } else {
            self.reject_busy(purpose, semantic_bytes)
        }
    }

    /// Flattens one queued snapshot and returns its exact token and purpose.
    ///
    /// The returned [`FlattenOutput`] owns the one full-size rendered allocation. The queue retains
    /// no output cache and drops its shared background handle before returning.
    pub fn process_next(&mut self) -> Option<DocumentRenderResult> {
        self.take_next().map(QueuedRender::render)
    }

    fn take_next(&mut self) -> Option<QueuedRender> {
        let queued = self.queued.pop_front()?;
        self.metrics.queued_items -= 1;
        self.metrics.queued_semantic_bytes -= queued.semantic_bytes;
        self.metrics.processed = self.metrics.processed.saturating_add(1);
        Some(queued)
    }

    /// Removes only queued work for `document_id`; running work and sibling documents are absent
    /// from this host-driven queue model and therefore cannot be affected.
    pub fn cancel_document(&mut self, document_id: DocumentId) -> CancelledRenderWork {
        let mut kept = VecDeque::with_capacity(self.queued.len());
        let mut cancelled = CancelledRenderWork::default();
        while let Some(queued) = self.queued.pop_front() {
            if queued.snapshot.token().document_id == document_id {
                cancelled.items += 1;
                cancelled.semantic_bytes += queued.semantic_bytes;
            } else {
                kept.push_back(queued);
            }
        }
        self.queued = kept;
        self.metrics.queued_items -= cancelled.items;
        self.metrics.queued_semantic_bytes -= cancelled.semantic_bytes;
        self.metrics.cancelled = self
            .metrics
            .cancelled
            .saturating_add(cancelled.items as u64);
        cancelled
    }

    pub(crate) fn discard_stale_previews(&mut self, current: DocumentOperationToken) {
        self.queued.retain(|work| {
            let token = work.snapshot.token();
            let discard = work.purpose == RenderPurpose::Preview
                && token.document_id == current.document_id
                && token.generation < current.generation;
            if discard {
                self.metrics.queued_items -= 1;
                self.metrics.queued_semantic_bytes -= work.semantic_bytes;
                self.metrics.superseded = self.metrics.superseded.saturating_add(1);
            }
            !discard
        });
    }

    fn enqueue_preview(
        &mut self,
        snapshot: DocumentRenderSnapshot,
        semantic_bytes: usize,
    ) -> Result<RenderEnqueueOutcome, RenderQueueError> {
        let token = snapshot.token();
        if self.queued.iter().any(|queued| {
            queued.purpose == RenderPurpose::Preview
                && queued.snapshot.token().document_id == token.document_id
                && queued.snapshot.token().generation >= token.generation
        }) {
            self.metrics.superseded = self.metrics.superseded.saturating_add(1);
            return Ok(RenderEnqueueOutcome::Superseded);
        }

        // A newer generation invalidates every older queued preview for this document even if
        // the replacement itself cannot be admitted. Otherwise known-stale content could render
        // after this request reports Busy.
        let mut kept = VecDeque::with_capacity(self.queued.len());
        let mut removed_items = 0_usize;
        let mut removed_bytes = 0_usize;
        while let Some(queued) = self.queued.pop_front() {
            if queued.purpose == RenderPurpose::Preview
                && queued.snapshot.token().document_id == token.document_id
            {
                removed_items += 1;
                removed_bytes += queued.semantic_bytes;
            } else {
                kept.push_back(queued);
            }
        }
        self.queued = kept;
        self.metrics.queued_items -= removed_items;
        self.metrics.queued_semantic_bytes -= removed_bytes;
        self.metrics.superseded = self.metrics.superseded.saturating_add(removed_items as u64);

        // Plan optional sibling-preview eviction without applying it. If the replacement cannot
        // fit even after that plan, siblings and outputs remain intact.
        let mut remove = vec![false; self.queued.len()];
        let mut optional_removed_items = 0_usize;
        let mut optional_removed_bytes = 0_usize;
        for (index, queued) in self.queued.iter().enumerate() {
            if self.fits_after_removal(
                1,
                semantic_bytes,
                optional_removed_items,
                optional_removed_bytes,
            ) {
                break;
            }
            if queued.purpose == RenderPurpose::Preview {
                remove[index] = true;
                optional_removed_items += 1;
                optional_removed_bytes += queued.semantic_bytes;
            }
        }
        if !self.fits_after_removal(
            1,
            semantic_bytes,
            optional_removed_items,
            optional_removed_bytes,
        ) {
            return self.reject_busy(RenderPurpose::Preview, semantic_bytes);
        }

        if optional_removed_items > 0 {
            let mut kept = VecDeque::with_capacity(self.queued.len() - optional_removed_items);
            for (index, queued) in self.queued.drain(..).enumerate() {
                if !remove[index] {
                    kept.push_back(queued);
                }
            }
            self.queued = kept;
            self.metrics.queued_items -= optional_removed_items;
            self.metrics.queued_semantic_bytes -= optional_removed_bytes;
            self.metrics.superseded = self
                .metrics
                .superseded
                .saturating_add(optional_removed_items as u64);
        }
        self.push(QueuedRender {
            snapshot,
            purpose: RenderPurpose::Preview,
            semantic_bytes,
        });
        Ok(RenderEnqueueOutcome::Queued {
            superseded_previews: removed_items + optional_removed_items,
        })
    }

    fn fits(&self, added_items: usize, added_bytes: usize) -> bool {
        self.fits_after_removal(added_items, added_bytes, 0, 0)
    }

    fn fits_after_removal(
        &self,
        added_items: usize,
        added_bytes: usize,
        removed_items: usize,
        removed_bytes: usize,
    ) -> bool {
        self.metrics
            .queued_items
            .checked_sub(removed_items)
            .and_then(|items| items.checked_add(added_items))
            .is_some_and(|items| items <= self.limits.max_items)
            && self
                .metrics
                .queued_semantic_bytes
                .checked_sub(removed_bytes)
                .and_then(|bytes| bytes.checked_add(added_bytes))
                .is_some_and(|bytes| bytes <= self.limits.max_semantic_bytes)
    }

    fn push(&mut self, queued: QueuedRender) {
        self.metrics.queued_items += 1;
        self.metrics.queued_semantic_bytes += queued.semantic_bytes;
        self.metrics.item_high_water = self.metrics.item_high_water.max(self.metrics.queued_items);
        self.metrics.semantic_byte_high_water = self
            .metrics
            .semantic_byte_high_water
            .max(self.metrics.queued_semantic_bytes);
        self.queued.push_back(queued);
    }

    fn reject_busy<T>(
        &mut self,
        purpose: RenderPurpose,
        requested_semantic_bytes: usize,
    ) -> Result<T, RenderQueueError> {
        self.metrics.rejected = self.metrics.rejected.saturating_add(1);
        Err(RenderQueueError::Busy {
            purpose,
            requested_semantic_bytes,
            queued_items: self.metrics.queued_items,
            queued_semantic_bytes: self.metrics.queued_semantic_bytes,
        })
    }
}

/// Deterministic serialized size of the semantic document; canonical background bytes are shared
/// per document and deliberately excluded from the queue budget.
pub fn snapshot_semantic_bytes(
    snapshot: &DocumentRenderSnapshot,
) -> Result<usize, RenderQueueError> {
    let mut counter = ByteCounter::default();
    serde_json::to_writer(&mut counter, snapshot.document())
        .map_err(RenderQueueError::SnapshotEncoding)?;
    Ok(counter.bytes)
}

#[derive(Default)]
struct ByteCounter {
    bytes: usize,
}

impl Write for ByteCounter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(buffer.len())
            .ok_or_else(|| io::Error::other("semantic size overflow"))?;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
