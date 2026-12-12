use runeshot_app::{
    DEFAULT_DOCUMENT_HISTORY_BYTES, DEFAULT_GLOBAL_HISTORY_BYTES, DesktopMessage,
    DocumentLifecycle, DocumentMetadata, DocumentRegistry, DocumentRoute, DocumentRuntime,
    DocumentRuntimeSummary, GateAcquire, GateRelease, HistoryBudgetPolicy, MessageSource,
    RecordingGate, RegistryChange, RegistryError, SelectorGate, document_window_key,
};
use runeshot_domain::{CaptureSessionId, DipRect, DocumentId, DocumentRect, RecordingSessionId};
use runeshot_editor::{EditCommand, HistoryMerge};
use runeshot_export::{PixelFormat, PixelSurface, Rgba8};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EditorIntent {
    Copy,
    Save,
}

type Message = DesktopMessage<(), (), EditorIntent, ()>;

fn runtime(id: DocumentId) -> DocumentRuntime {
    let background = PixelSurface::new(
        100,
        80,
        PixelFormat::Rgba8,
        Rgba8 {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 255,
        },
    )
    .unwrap();
    let viewport = DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap();
    DocumentRuntime::new(id, background, viewport, 1.0).unwrap()
}

fn edit(runtime: &mut DocumentRuntime, inset: f64) {
    let before = runtime.editor().document().crop();
    let after =
        DocumentRect::from_xywh(inset, inset, 100.0 - inset * 2.0, 80.0 - inset * 2.0).unwrap();
    runtime
        .execute(EditCommand::SetCrop { before, after }, HistoryMerge::Never)
        .unwrap();
}

fn open(registry: &mut DocumentRegistry, id: DocumentId, title: &str) {
    registry
        .begin_open(id, DocumentMetadata::new(title))
        .unwrap();
    registry.mark_open(id).unwrap();
}

#[test]
fn document_messages_route_by_source_identity() {
    let first = DocumentId::new();
    let second = DocumentId::new();
    let first_message = Message::Document {
        document_id: first,
        intent: EditorIntent::Copy,
    };
    let second_message = Message::Document {
        document_id: second,
        intent: EditorIntent::Copy,
    };
    let first_save = Message::Document {
        document_id: first,
        intent: EditorIntent::Save,
    };
    let second_save = Message::Document {
        document_id: second,
        intent: EditorIntent::Save,
    };

    assert_eq!(first_message.source(), MessageSource::Document(first));
    assert_eq!(second_message.source(), MessageSource::Document(second));
    assert_ne!(first_message.source(), second_message.source());
    assert_eq!(first_save.source(), MessageSource::Document(first));
    assert_eq!(second_save.source(), MessageSource::Document(second));
}

#[test]
fn durable_document_metadata_round_trips_through_json() {
    let mut metadata = DocumentMetadata::new("Capture 42").with_recovery_key("recovery-42");
    metadata.set_dirty(true);

    let json = serde_json::to_string(&metadata).unwrap();
    let restored: DocumentMetadata = serde_json::from_str(&json).unwrap();

    assert_eq!(restored, metadata);
    assert_eq!(restored.title(), "Capture 42");
    assert!(restored.is_dirty());
    assert_eq!(restored.recovery_key(), Some("recovery-42"));
}

#[test]
fn closing_middle_document_keeps_siblings_and_is_idempotent() {
    let mut registry = DocumentRegistry::default();
    let ids = [DocumentId::new(), DocumentId::new(), DocumentId::new()];
    for (index, id) in ids.into_iter().enumerate() {
        registry
            .begin_open(id, DocumentMetadata::new(format!("Capture {}", index + 1)))
            .unwrap();
        assert_eq!(registry.mark_open(id).unwrap(), RegistryChange::Changed);
    }

    assert_eq!(registry.begin_close(ids[1]), RegistryChange::Changed);
    assert_eq!(registry.begin_close(ids[1]), RegistryChange::Unchanged);
    let removed = registry.finish_close(ids[1]).unwrap().unwrap();
    assert_eq!(removed.id(), ids[1]);
    assert_eq!(registry.finish_close(ids[1]).unwrap(), None);
    assert_eq!(registry.begin_close(ids[1]), RegistryChange::Missing);

    assert_eq!(registry.len(), 2);
    assert_eq!(
        registry.get(ids[0]).unwrap().lifecycle(),
        DocumentLifecycle::Open
    );
    assert_eq!(
        registry.get(ids[2]).unwrap().lifecycle(),
        DocumentLifecycle::Open
    );
}

#[test]
fn window_keys_are_stable_and_unique() {
    let first = DocumentId::new();
    let second = DocumentId::new();
    assert_eq!(document_window_key(first), format!("editor-{first}"));
    assert_ne!(document_window_key(first), document_window_key(second));
}

#[test]
fn selector_and_recording_gates_are_exclusive_and_stale_safe() {
    let first_capture = CaptureSessionId::new();
    let second_capture = CaptureSessionId::new();
    let mut selector = SelectorGate::default();
    assert_eq!(selector.acquire(first_capture), GateAcquire::Acquired);
    assert_eq!(
        selector.acquire(second_capture),
        GateAcquire::AlreadyActive(first_capture)
    );
    assert_eq!(
        selector.release(second_capture),
        GateRelease::Stale(first_capture)
    );
    assert_eq!(selector.release(first_capture), GateRelease::Released);
    assert_eq!(selector.release(first_capture), GateRelease::Inactive);

    let first_recording = RecordingSessionId::new();
    let second_recording = RecordingSessionId::new();
    let mut recording = RecordingGate::default();
    assert_eq!(recording.acquire(first_recording), GateAcquire::Acquired);
    assert_eq!(
        recording.acquire(second_recording),
        GateAcquire::AlreadyActive(first_recording)
    );
}

#[test]
fn default_history_budget_matches_product_policy() {
    let registry = DocumentRegistry::default();
    assert_eq!(
        registry.policy().per_document_bytes(),
        DEFAULT_DOCUMENT_HISTORY_BYTES
    );
    assert_eq!(
        registry.policy().global_bytes(),
        DEFAULT_GLOBAL_HISTORY_BYTES
    );
}

#[test]
fn history_accounting_rejects_per_document_and_global_overages_atomically() {
    let policy = HistoryBudgetPolicy::new(10, 15).unwrap();
    let mut registry = DocumentRegistry::new(policy);
    let first = DocumentId::new();
    let second = DocumentId::new();
    registry
        .begin_open(first, DocumentMetadata::new("First"))
        .unwrap();
    registry
        .begin_open(second, DocumentMetadata::new("Second"))
        .unwrap();

    assert_eq!(
        registry.set_history_bytes(first, 9).unwrap(),
        RegistryChange::Changed
    );
    assert_eq!(
        registry.set_history_bytes(first, 11),
        Err(RegistryError::DocumentHistoryBudgetExceeded {
            id: first,
            requested: 11,
            limit: 10,
        })
    );
    assert_eq!(registry.get(first).unwrap().resources().history_bytes(), 9);
    assert_eq!(registry.total_history_bytes(), 9);

    assert_eq!(
        registry.set_history_bytes(second, 7),
        Err(RegistryError::GlobalHistoryBudgetExceeded {
            requested: 16,
            limit: 15,
        })
    );
    assert_eq!(registry.get(second).unwrap().resources().history_bytes(), 0);
    assert_eq!(registry.total_history_bytes(), 9);

    registry.set_history_bytes(second, 6).unwrap();
    assert_eq!(registry.total_history_bytes(), 15);
    registry.begin_close(first);
    registry.finish_close(first).unwrap();
    assert_eq!(registry.total_history_bytes(), 6);
}

#[test]
fn registry_rejects_duplicate_and_invalid_lifecycle_transitions() {
    let mut registry = DocumentRegistry::default();
    let id = DocumentId::new();
    registry
        .begin_open(id, DocumentMetadata::new("Capture"))
        .unwrap();
    assert_eq!(
        registry.begin_open(id, DocumentMetadata::new("Duplicate")),
        Err(RegistryError::DuplicateDocument(id))
    );
    assert_eq!(
        registry.finish_close(id),
        Err(RegistryError::InvalidLifecycle {
            id,
            from: DocumentLifecycle::Opening,
            to: DocumentLifecycle::Closing,
        })
    );
}

#[test]
fn routing_and_mutation_reject_late_work_during_and_after_close() {
    let mut registry = DocumentRegistry::default();
    let id = DocumentId::new();
    registry
        .begin_open(id, DocumentMetadata::new("Capture"))
        .unwrap();
    assert_eq!(registry.route(id), DocumentRoute::Opening);
    registry.mark_open(id).unwrap();
    assert_eq!(registry.route(id), DocumentRoute::Open);
    registry.set_history_bytes(id, 1024).unwrap();

    let late_copy = Message::Document {
        document_id: id,
        intent: EditorIntent::Copy,
    };
    let late_save = Message::Document {
        document_id: id,
        intent: EditorIntent::Save,
    };
    assert_eq!(registry.begin_close(id), RegistryChange::Changed);
    assert_eq!(registry.route(id), DocumentRoute::Closing);
    assert_eq!(late_copy.source(), MessageSource::Document(id));
    assert_eq!(late_save.source(), MessageSource::Document(id));
    assert_eq!(
        registry.set_dirty(id, true),
        Err(RegistryError::DocumentNotMutable {
            id,
            lifecycle: DocumentLifecycle::Closing,
        })
    );
    assert_eq!(
        registry.set_history_bytes(id, 2048),
        Err(RegistryError::DocumentNotMutable {
            id,
            lifecycle: DocumentLifecycle::Closing,
        })
    );
    assert_eq!(registry.total_history_bytes(), 1024);

    registry.finish_close(id).unwrap();
    assert_eq!(registry.route(id), DocumentRoute::Missing);
    assert_eq!(registry.begin_close(id), RegistryChange::Missing);
    assert_eq!(registry.finish_close(id).unwrap(), None);
    assert_eq!(registry.ids().collect::<Vec<_>>(), []);
}

#[test]
fn registry_generation_starts_with_runtime_and_requires_an_open_document() {
    let id = DocumentId::new();
    let runtime = runtime(id);
    let mut registry = DocumentRegistry::default();
    registry
        .begin_open(id, DocumentMetadata::new("Capture"))
        .unwrap();

    assert_eq!(registry.current_generation(id), Some(runtime.generation()));
    assert!(!registry.accepts(runtime.operation_token()));
    assert_eq!(
        registry.apply_runtime_summary(id, runtime.summary()),
        Err(RegistryError::DocumentNotMutable {
            id,
            lifecycle: DocumentLifecycle::Opening,
        })
    );
    registry.mark_open(id).unwrap();
    assert!(registry.accepts(runtime.operation_token()));
    assert_eq!(
        registry
            .apply_runtime_summary(id, runtime.summary())
            .unwrap(),
        RegistryChange::Unchanged
    );
}

#[test]
fn summary_routing_rejects_cross_document_stale_and_closing_work_atomically() {
    let first_id = DocumentId::new();
    let second_id = DocumentId::new();
    let mut first = runtime(first_id);
    let second = runtime(second_id);
    edit(&mut first, 5.0);
    let stale = first.summary();
    edit(&mut first, 10.0);
    let current = first.summary();

    let mut registry = DocumentRegistry::default();
    open(&mut registry, first_id, "First");
    open(&mut registry, second_id, "Second");
    assert_eq!(
        registry.apply_runtime_summary(first_id, second.summary()),
        Err(RegistryError::DocumentIdentityMismatch {
            expected: first_id,
            actual: second_id,
        })
    );
    assert_eq!(registry.current_generation(first_id).unwrap().get(), 0);
    assert_eq!(registry.total_history_bytes(), 0);

    registry.apply_runtime_summary(first_id, current).unwrap();
    let accepted_entry = registry.get(first_id).unwrap().clone();
    let accepted_total = registry.total_history_bytes();
    assert!(registry.accepts(current.token()));
    assert!(!registry.accepts(stale.token()));
    assert_eq!(
        registry.apply_runtime_summary(first_id, stale),
        Err(RegistryError::StaleDocumentGeneration {
            id: first_id,
            current: current.token().generation,
            received: stale.token().generation,
        })
    );
    assert_eq!(registry.get(first_id).unwrap(), &accepted_entry);
    assert_eq!(registry.total_history_bytes(), accepted_total);

    registry.begin_close(first_id);
    assert!(!registry.accepts(current.token()));
    assert_eq!(
        registry.apply_runtime_summary(first_id, current),
        Err(RegistryError::DocumentNotMutable {
            id: first_id,
            lifecycle: DocumentLifecycle::Closing,
        })
    );
    assert_eq!(registry.total_history_bytes(), accepted_total);
    registry.finish_close(first_id).unwrap();
    assert_eq!(
        registry.apply_runtime_summary(first_id, current),
        Err(RegistryError::UnknownDocument(first_id))
    );
    assert_eq!(registry.current_generation(first_id), None);
    assert_eq!(registry.total_history_bytes(), 0);
}

#[test]
fn same_generation_save_can_clean_but_delayed_dirty_summary_cannot_restore_dirty() {
    let id = DocumentId::new();
    let mut runtime = runtime(id);
    edit(&mut runtime, 5.0);
    let dirty = runtime.summary();
    let mut registry = DocumentRegistry::default();
    open(&mut registry, id, "Capture");
    registry.apply_runtime_summary(id, dirty).unwrap();
    assert!(registry.get(id).unwrap().metadata().is_dirty());

    assert!(runtime.mark_saved(dirty.token()));
    let clean = runtime.summary();
    assert_eq!(clean.token(), dirty.token());
    assert_eq!(
        registry.apply_runtime_summary(id, clean).unwrap(),
        RegistryChange::Changed
    );
    assert!(!registry.get(id).unwrap().metadata().is_dirty());
    assert!(registry.accepts(clean.token()));

    assert_eq!(
        registry.apply_runtime_summary(id, dirty),
        Err(RegistryError::ConflictingDocumentSummary {
            id,
            generation: clean.token().generation,
        })
    );
    assert!(!registry.get(id).unwrap().metadata().is_dirty());
    assert_eq!(
        registry.get(id).unwrap().resources().history_bytes(),
        clean.retained_history_bytes()
    );
}

#[test]
fn summary_history_limits_are_atomic_and_isolated_across_three_documents() {
    let ids = [DocumentId::new(), DocumentId::new(), DocumentId::new()];
    let mut runtimes = ids.map(runtime);
    for runtime in &mut runtimes {
        edit(runtime, 5.0);
    }
    let summaries = runtimes.each_ref().map(DocumentRuntime::summary);
    let history_bytes = summaries[0].retained_history_bytes();
    assert!(history_bytes > 0);
    assert!(
        summaries
            .iter()
            .all(|summary| summary.retained_history_bytes() == history_bytes)
    );

    let policy = HistoryBudgetPolicy::new(history_bytes, history_bytes * 2).unwrap();
    let mut registry = DocumentRegistry::new(policy);
    for (index, id) in ids.into_iter().enumerate() {
        open(&mut registry, id, &format!("Capture {}", index + 1));
    }

    let oversized = DocumentRuntimeSummary::new(summaries[2].token(), true, history_bytes + 1);
    assert_eq!(
        registry.apply_runtime_summary(ids[2], oversized),
        Err(RegistryError::DocumentHistoryBudgetExceeded {
            id: ids[2],
            requested: history_bytes + 1,
            limit: history_bytes,
        })
    );
    assert_eq!(registry.current_generation(ids[2]).unwrap().get(), 0);
    assert_eq!(registry.total_history_bytes(), 0);

    registry
        .apply_runtime_summary(ids[0], summaries[0])
        .unwrap();
    registry
        .apply_runtime_summary(ids[1], summaries[1])
        .unwrap();
    assert_eq!(registry.total_history_bytes(), history_bytes * 2);
    let first = registry.get(ids[0]).unwrap().clone();
    let second = registry.get(ids[1]).unwrap().clone();
    assert_eq!(
        registry.apply_runtime_summary(ids[2], summaries[2]),
        Err(RegistryError::GlobalHistoryBudgetExceeded {
            requested: history_bytes * 3,
            limit: history_bytes * 2,
        })
    );
    assert_eq!(registry.get(ids[0]).unwrap(), &first);
    assert_eq!(registry.get(ids[1]).unwrap(), &second);
    assert_eq!(registry.current_generation(ids[2]).unwrap().get(), 0);
    assert!(!registry.get(ids[2]).unwrap().metadata().is_dirty());
    assert_eq!(registry.get(ids[2]).unwrap().resources().history_bytes(), 0);
    assert_eq!(registry.total_history_bytes(), history_bytes * 2);
}
