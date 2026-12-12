//! Pure multi-document ownership, routing, and exclusive-session contracts.

use std::collections::BTreeMap;

use runeshot_domain::{CaptureSessionId, DocumentId, RecordingSessionId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::document_runtime::{DocumentGeneration, DocumentOperationToken, DocumentRuntimeSummary};

const MIB: usize = 1024 * 1024;

/// Initial retained undo/redo budget for one document.
pub const DEFAULT_DOCUMENT_HISTORY_BYTES: usize = 32 * MIB;
/// Initial retained undo/redo budget shared by every open document.
pub const DEFAULT_GLOBAL_HISTORY_BYTES: usize = 128 * MIB;

/// Identifies the owner of a broker message without depending on UI or platform types.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MessageSource {
    Broker,
    Selector(CaptureSessionId),
    Document(DocumentId),
    Recording(RecordingSessionId),
}

/// Source-scoped broker message with payloads supplied by the integrating layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopMessage<BrokerIntent, SelectorIntent, DocumentIntent, RecordingIntent> {
    Broker(BrokerIntent),
    Selector {
        session_id: CaptureSessionId,
        intent: SelectorIntent,
    },
    Document {
        document_id: DocumentId,
        intent: DocumentIntent,
    },
    Recording {
        session_id: RecordingSessionId,
        intent: RecordingIntent,
    },
}

impl<BrokerIntent, SelectorIntent, DocumentIntent, RecordingIntent>
    DesktopMessage<BrokerIntent, SelectorIntent, DocumentIntent, RecordingIntent>
{
    /// Returns the stable source used to route or reject stale work.
    #[must_use]
    pub const fn source(&self) -> MessageSource {
        match self {
            Self::Broker(_) => MessageSource::Broker,
            Self::Selector { session_id, .. } => MessageSource::Selector(*session_id),
            Self::Document { document_id, .. } => MessageSource::Document(*document_id),
            Self::Recording { session_id, .. } => MessageSource::Recording(*session_id),
        }
    }
}

/// Process-wide history limits enforced by [`DocumentRegistry`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryBudgetPolicy {
    per_document_bytes: usize,
    global_bytes: usize,
}

impl HistoryBudgetPolicy {
    pub const fn new(
        per_document_bytes: usize,
        global_bytes: usize,
    ) -> Result<Self, HistoryBudgetPolicyError> {
        if per_document_bytes == 0 {
            return Err(HistoryBudgetPolicyError::ZeroPerDocument);
        }
        if global_bytes == 0 {
            return Err(HistoryBudgetPolicyError::ZeroGlobal);
        }
        if per_document_bytes > global_bytes {
            return Err(HistoryBudgetPolicyError::PerDocumentExceedsGlobal {
                per_document_bytes,
                global_bytes,
            });
        }
        Ok(Self {
            per_document_bytes,
            global_bytes,
        })
    }

    #[must_use]
    pub const fn per_document_bytes(self) -> usize {
        self.per_document_bytes
    }

    #[must_use]
    pub const fn global_bytes(self) -> usize {
        self.global_bytes
    }
}

impl Default for HistoryBudgetPolicy {
    fn default() -> Self {
        Self {
            per_document_bytes: DEFAULT_DOCUMENT_HISTORY_BYTES,
            global_bytes: DEFAULT_GLOBAL_HISTORY_BYTES,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum HistoryBudgetPolicyError {
    #[error("per-document history budget must be non-zero")]
    ZeroPerDocument,
    #[error("global history budget must be non-zero")]
    ZeroGlobal,
    #[error(
        "per-document history budget {per_document_bytes} exceeds global budget {global_bytes}"
    )]
    PerDocumentExceedsGlobal {
        per_document_bytes: usize,
        global_bytes: usize,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentLifecycle {
    Opening,
    Open,
    Closing,
}

/// Durable/product metadata that does not contain UI handles or native resources.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DocumentMetadata {
    title: String,
    dirty: bool,
    recovery_key: Option<String>,
}

impl DocumentMetadata {
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            dirty: false,
            recovery_key: None,
        }
    }

    #[must_use]
    pub fn with_recovery_key(mut self, recovery_key: impl Into<String>) -> Self {
        self.recovery_key = Some(recovery_key.into());
        self
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    #[must_use]
    pub fn recovery_key(&self) -> Option<&str> {
        self.recovery_key.as_deref()
    }

    pub fn set_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DocumentResourceUsage {
    history_bytes: usize,
}

impl DocumentResourceUsage {
    #[must_use]
    pub const fn history_bytes(self) -> usize {
        self.history_bytes
    }
}

/// Registry entry for one independent editor window/document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentEntry {
    id: DocumentId,
    window_key: String,
    lifecycle: DocumentLifecycle,
    metadata: DocumentMetadata,
    resources: DocumentResourceUsage,
    generation: DocumentGeneration,
}

impl DocumentEntry {
    #[must_use]
    pub const fn id(&self) -> DocumentId {
        self.id
    }

    #[must_use]
    pub fn window_key(&self) -> &str {
        &self.window_key
    }

    #[must_use]
    pub const fn lifecycle(&self) -> DocumentLifecycle {
        self.lifecycle
    }

    #[must_use]
    pub const fn metadata(&self) -> &DocumentMetadata {
        &self.metadata
    }

    #[must_use]
    pub const fn resources(&self) -> DocumentResourceUsage {
        self.resources
    }

    #[must_use]
    pub const fn generation(&self) -> DocumentGeneration {
        self.generation
    }
}

/// Stable Rune window key derived only from document identity.
#[must_use]
pub fn document_window_key(id: DocumentId) -> String {
    format!("editor-{id}")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistryChange {
    Changed,
    Unchanged,
    Missing,
}

/// Lifecycle classification used by the broker before routing document-scoped work.
///
/// Only `Open` accepts user operations such as Copy, Save, Undo, and Redo. `Opening` may receive
/// construction completions, while `Closing` and `Missing` make late work stale and ignorable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocumentRoute {
    Open,
    Opening,
    Closing,
    Missing,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RegistryError {
    #[error("document {0} is already registered")]
    DuplicateDocument(DocumentId),
    #[error("document {0} is not registered")]
    UnknownDocument(DocumentId),
    #[error("document {id} cannot transition from {from:?} to {to:?}")]
    InvalidLifecycle {
        id: DocumentId,
        from: DocumentLifecycle,
        to: DocumentLifecycle,
    },
    #[error(
        "document {id} requested {requested} history bytes, exceeding per-document limit {limit}"
    )]
    DocumentHistoryBudgetExceeded {
        id: DocumentId,
        requested: usize,
        limit: usize,
    },
    #[error("global history usage would be {requested} bytes, exceeding limit {limit}")]
    GlobalHistoryBudgetExceeded { requested: usize, limit: usize },
    #[error("document {id} cannot be mutated while it is {lifecycle:?}")]
    DocumentNotMutable {
        id: DocumentId,
        lifecycle: DocumentLifecycle,
    },
    #[error("document summary for {actual} was routed to {expected}")]
    DocumentIdentityMismatch {
        expected: DocumentId,
        actual: DocumentId,
    },
    #[error(
        "document {id} summary generation {received:?} is older than current generation {current:?}"
    )]
    StaleDocumentGeneration {
        id: DocumentId,
        current: DocumentGeneration,
        received: DocumentGeneration,
    },
    #[error("document {id} summary conflicts with the accepted state at generation {generation:?}")]
    ConflictingDocumentSummary {
        id: DocumentId,
        generation: DocumentGeneration,
    },
    #[error("history usage arithmetic overflowed")]
    HistoryUsageOverflow,
}

/// Pure registry for open documents and their process-wide resource accounting.
#[derive(Debug)]
pub struct DocumentRegistry {
    entries: BTreeMap<DocumentId, DocumentEntry>,
    policy: HistoryBudgetPolicy,
    total_history_bytes: usize,
}

impl Default for DocumentRegistry {
    fn default() -> Self {
        Self::new(HistoryBudgetPolicy::default())
    }
}

impl DocumentRegistry {
    #[must_use]
    pub const fn new(policy: HistoryBudgetPolicy) -> Self {
        Self {
            entries: BTreeMap::new(),
            policy,
            total_history_bytes: 0,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub const fn policy(&self) -> HistoryBudgetPolicy {
        self.policy
    }

    #[must_use]
    pub const fn total_history_bytes(&self) -> usize {
        self.total_history_bytes
    }

    #[must_use]
    pub fn get(&self, id: DocumentId) -> Option<&DocumentEntry> {
        self.entries.get(&id)
    }

    /// Classifies a routed document intent without exposing mutable registry state.
    #[must_use]
    pub fn route(&self, id: DocumentId) -> DocumentRoute {
        match self.entries.get(&id).map(DocumentEntry::lifecycle) {
            Some(DocumentLifecycle::Open) => DocumentRoute::Open,
            Some(DocumentLifecycle::Opening) => DocumentRoute::Opening,
            Some(DocumentLifecycle::Closing) => DocumentRoute::Closing,
            None => DocumentRoute::Missing,
        }
    }

    /// Iterates stable identities for broker shutdown/finalization without exposing native handles.
    pub fn ids(&self) -> impl ExactSizeIterator<Item = DocumentId> + '_ {
        self.entries.keys().copied()
    }

    pub fn begin_open(
        &mut self,
        id: DocumentId,
        metadata: DocumentMetadata,
    ) -> Result<&DocumentEntry, RegistryError> {
        if self.entries.contains_key(&id) {
            return Err(RegistryError::DuplicateDocument(id));
        }
        self.entries.insert(
            id,
            DocumentEntry {
                id,
                window_key: document_window_key(id),
                lifecycle: DocumentLifecycle::Opening,
                metadata,
                resources: DocumentResourceUsage::default(),
                // DocumentRuntime starts at this same semantic generation.
                generation: DocumentGeneration::default(),
            },
        );
        Ok(self
            .entries
            .get(&id)
            .expect("an entry inserted into the registry must be present"))
    }

    pub fn mark_open(&mut self, id: DocumentId) -> Result<RegistryChange, RegistryError> {
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(RegistryError::UnknownDocument(id))?;
        match entry.lifecycle {
            DocumentLifecycle::Opening => {
                entry.lifecycle = DocumentLifecycle::Open;
                Ok(RegistryChange::Changed)
            }
            DocumentLifecycle::Open => Ok(RegistryChange::Unchanged),
            DocumentLifecycle::Closing => Err(RegistryError::InvalidLifecycle {
                id,
                from: DocumentLifecycle::Closing,
                to: DocumentLifecycle::Open,
            }),
        }
    }

    /// Starts closing. Repeated or stale close requests are harmless.
    pub fn begin_close(&mut self, id: DocumentId) -> RegistryChange {
        let Some(entry) = self.entries.get_mut(&id) else {
            return RegistryChange::Missing;
        };
        if entry.lifecycle == DocumentLifecycle::Closing {
            return RegistryChange::Unchanged;
        }
        entry.lifecycle = DocumentLifecycle::Closing;
        RegistryChange::Changed
    }

    /// Removes a closing entry. A duplicate/stale completion returns `Ok(None)`.
    pub fn finish_close(&mut self, id: DocumentId) -> Result<Option<DocumentEntry>, RegistryError> {
        let Some(entry) = self.entries.get(&id) else {
            return Ok(None);
        };
        if entry.lifecycle != DocumentLifecycle::Closing {
            return Err(RegistryError::InvalidLifecycle {
                id,
                from: entry.lifecycle,
                to: DocumentLifecycle::Closing,
            });
        }
        let removed = self
            .entries
            .remove(&id)
            .expect("a checked registry entry must still be present");
        self.total_history_bytes -= removed.resources.history_bytes;
        Ok(Some(removed))
    }

    pub fn set_dirty(
        &mut self,
        id: DocumentId,
        dirty: bool,
    ) -> Result<RegistryChange, RegistryError> {
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(RegistryError::UnknownDocument(id))?;
        if entry.lifecycle == DocumentLifecycle::Closing {
            return Err(RegistryError::DocumentNotMutable {
                id,
                lifecycle: entry.lifecycle,
            });
        }
        if entry.metadata.is_dirty() == dirty {
            return Ok(RegistryChange::Unchanged);
        }
        entry.metadata.set_dirty(dirty);
        Ok(RegistryChange::Changed)
    }

    /// Replaces a document's retained history usage atomically after checking both limits.
    pub fn set_history_bytes(
        &mut self,
        id: DocumentId,
        history_bytes: usize,
    ) -> Result<RegistryChange, RegistryError> {
        let entry = self
            .entries
            .get(&id)
            .ok_or(RegistryError::UnknownDocument(id))?;
        if entry.lifecycle == DocumentLifecycle::Closing {
            return Err(RegistryError::DocumentNotMutable {
                id,
                lifecycle: entry.lifecycle,
            });
        }
        let previous = entry.resources.history_bytes;
        if previous == history_bytes {
            return Ok(RegistryChange::Unchanged);
        }
        if history_bytes > self.policy.per_document_bytes {
            return Err(RegistryError::DocumentHistoryBudgetExceeded {
                id,
                requested: history_bytes,
                limit: self.policy.per_document_bytes,
            });
        }
        let without_previous = self
            .total_history_bytes
            .checked_sub(previous)
            .ok_or(RegistryError::HistoryUsageOverflow)?;
        let requested_total = without_previous
            .checked_add(history_bytes)
            .ok_or(RegistryError::HistoryUsageOverflow)?;
        if requested_total > self.policy.global_bytes {
            return Err(RegistryError::GlobalHistoryBudgetExceeded {
                requested: requested_total,
                limit: self.policy.global_bytes,
            });
        }
        let entry = self
            .entries
            .get_mut(&id)
            .expect("a checked registry entry must still be present");
        entry.resources.history_bytes = history_bytes;
        self.total_history_bytes = requested_total;
        Ok(RegistryChange::Changed)
    }

    /// Returns the latest semantic generation mirrored for a registered document.
    #[must_use]
    pub fn current_generation(&self, id: DocumentId) -> Option<DocumentGeneration> {
        self.entries.get(&id).map(DocumentEntry::generation)
    }

    /// Whether an operation token is current and its document is open for routed work.
    #[must_use]
    pub fn accepts(&self, token: DocumentOperationToken) -> bool {
        self.entries.get(&token.document_id).is_some_and(|entry| {
            entry.lifecycle == DocumentLifecycle::Open && entry.generation == token.generation
        })
    }

    /// Atomically mirrors one runtime summary after identity, lifecycle, ordering, and both
    /// history budgets have been validated.
    ///
    /// A higher generation replaces the prior mirror. At the current generation an exact replay
    /// is harmless, and the only permitted state transition is the save completion from dirty to
    /// clean. This prevents a delayed same-generation pre-save summary from making a clean entry
    /// dirty again.
    pub fn apply_runtime_summary(
        &mut self,
        expected_id: DocumentId,
        summary: DocumentRuntimeSummary,
    ) -> Result<RegistryChange, RegistryError> {
        let token = summary.token();
        if token.document_id != expected_id {
            return Err(RegistryError::DocumentIdentityMismatch {
                expected: expected_id,
                actual: token.document_id,
            });
        }
        let entry = self
            .entries
            .get(&expected_id)
            .ok_or(RegistryError::UnknownDocument(expected_id))?;
        if entry.lifecycle != DocumentLifecycle::Open {
            return Err(RegistryError::DocumentNotMutable {
                id: expected_id,
                lifecycle: entry.lifecycle,
            });
        }
        if token.generation < entry.generation {
            return Err(RegistryError::StaleDocumentGeneration {
                id: expected_id,
                current: entry.generation,
                received: token.generation,
            });
        }
        if token.generation == entry.generation
            && (summary.retained_history_bytes() != entry.resources.history_bytes
                || (!entry.metadata.is_dirty() && summary.is_dirty()))
        {
            return Err(RegistryError::ConflictingDocumentSummary {
                id: expected_id,
                generation: token.generation,
            });
        }

        let history_bytes = summary.retained_history_bytes();
        if history_bytes > self.policy.per_document_bytes {
            return Err(RegistryError::DocumentHistoryBudgetExceeded {
                id: expected_id,
                requested: history_bytes,
                limit: self.policy.per_document_bytes,
            });
        }
        let without_previous = self
            .total_history_bytes
            .checked_sub(entry.resources.history_bytes)
            .ok_or(RegistryError::HistoryUsageOverflow)?;
        let requested_total = without_previous
            .checked_add(history_bytes)
            .ok_or(RegistryError::HistoryUsageOverflow)?;
        if requested_total > self.policy.global_bytes {
            return Err(RegistryError::GlobalHistoryBudgetExceeded {
                requested: requested_total,
                limit: self.policy.global_bytes,
            });
        }

        let changed = token.generation != entry.generation
            || summary.is_dirty() != entry.metadata.is_dirty()
            || history_bytes != entry.resources.history_bytes;
        if !changed {
            return Ok(RegistryChange::Unchanged);
        }
        let entry = self
            .entries
            .get_mut(&expected_id)
            .expect("a validated registry entry must still be present");
        entry.generation = token.generation;
        entry.metadata.set_dirty(summary.is_dirty());
        entry.resources.history_bytes = history_bytes;
        self.total_history_bytes = requested_total;
        Ok(RegistryChange::Changed)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateAcquire<Id> {
    Acquired,
    AlreadyActive(Id),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateRelease<Id> {
    Released,
    Inactive,
    Stale(Id),
}

/// Allows at most one active session of a typed identity.
#[derive(Clone, Copy, Debug)]
pub struct ExclusiveSessionGate<Id> {
    active: Option<Id>,
}

impl<Id> Default for ExclusiveSessionGate<Id> {
    fn default() -> Self {
        Self { active: None }
    }
}

impl<Id: Copy + Eq> ExclusiveSessionGate<Id> {
    #[must_use]
    pub const fn active(&self) -> Option<Id> {
        self.active
    }

    pub fn acquire(&mut self, id: Id) -> GateAcquire<Id> {
        if let Some(active) = self.active {
            GateAcquire::AlreadyActive(active)
        } else {
            self.active = Some(id);
            GateAcquire::Acquired
        }
    }

    pub fn release(&mut self, id: Id) -> GateRelease<Id> {
        match self.active {
            Some(active) if active == id => {
                self.active = None;
                GateRelease::Released
            }
            Some(active) => GateRelease::Stale(active),
            None => GateRelease::Inactive,
        }
    }
}

pub type SelectorGate = ExclusiveSessionGate<CaptureSessionId>;
pub type RecordingGate = ExclusiveSessionGate<RecordingSessionId>;
