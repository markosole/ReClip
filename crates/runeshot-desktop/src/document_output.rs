//! Bounded prepared document output and the final generation publication gate.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use runeshot_app::{
    DocumentOperationToken, DocumentRegistry, ExportArtifactId, ImageCompression, ImageFormat,
    ScreenshotPreferences,
};
use runeshot_capture::{PixelFormat as CapturePixelFormat, PixelSize};
use runeshot_export::{
    PixelFormat, PixelSurface, PngCompression, PngOptions, RenderNotice, encode_jpeg,
    encode_png_with_compression,
};
use runeshot_platform_windows::{ClipboardImage, WindowsClipboard, publish_file_atomically};
use thiserror::Error;

use crate::{DocumentRenderResult, RenderPurpose};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PendingOutputLimits {
    pub max_items: usize,
    pub max_bytes: usize,
}

impl PendingOutputLimits {
    pub(crate) const fn new(max_items: usize, max_bytes: usize) -> Self {
        assert!(max_items > 0, "pending output item limit must be non-zero");
        assert!(max_bytes > 0, "pending output byte limit must be non-zero");
        Self {
            max_items,
            max_bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PendingOutputMetrics {
    pub items: usize,
    pub bytes: usize,
    pub item_high_water: usize,
    pub byte_high_water: usize,
    pub rejected: u64,
    pub cancelled: u64,
    pub published: u64,
    pub discarded: u64,
}

#[derive(Debug)]
enum PreparedDocumentOutput {
    Copy(ClipboardImage),
    Save {
        destination: PathBuf,
        encoded: Vec<u8>,
    },
    Failed(String),
}

impl PreparedDocumentOutput {
    fn bytes(&self) -> usize {
        match self {
            Self::Copy(image) => image.bytes().len(),
            Self::Save { encoded, .. } => encoded.len(),
            Self::Failed(_) => 0,
        }
    }
}

#[derive(Debug)]
struct PendingDocumentOutput {
    token: DocumentOperationToken,
    prepared: PreparedDocumentOutput,
}

pub(crate) trait DocumentOutputPublisher {
    fn publish_clipboard(&mut self, image: &ClipboardImage) -> Result<(), String>;
    fn prepare_file_parent(&mut self, destination: &Path) -> Result<(), String>;
    fn publish_file(&mut self, destination: &Path, encoded: &[u8]) -> Result<(), String>;
}

#[derive(Default)]
pub(crate) struct WindowsDocumentOutputPublisher;

impl DocumentOutputPublisher for WindowsDocumentOutputPublisher {
    fn publish_clipboard(&mut self, image: &ClipboardImage) -> Result<(), String> {
        WindowsClipboard
            .publish(image)
            .map_err(|error| error.to_string())
    }

    fn prepare_file_parent(&mut self, destination: &Path) -> Result<(), String> {
        let parent = destination
            .parent()
            .ok_or_else(|| "save destination has no parent directory".to_owned())?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create save folder {}: {error}", parent.display()))
    }

    fn publish_file(&mut self, destination: &Path, encoded: &[u8]) -> Result<(), String> {
        publish_file_atomically(destination, encoded).map_err(|error| error.to_string())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ImageSave {
    pub destination: PathBuf,
    format: ImageFormat,
    compression: ImageCompression,
}

impl ImageSave {
    pub(crate) fn new(destination: PathBuf, preferences: &ScreenshotPreferences) -> Self {
        Self {
            destination,
            format: preferences.format,
            compression: preferences.compression,
        }
    }

    fn encode(&self, surface: &PixelSurface) -> Result<Vec<u8>, String> {
        match self.format {
            ImageFormat::Jpeg => encode_jpeg(surface, self.compression.jpeg_quality())
                .map_err(|error| error.to_string()),
            ImageFormat::Png => {
                let compression = match self.compression {
                    ImageCompression::Fast => PngCompression::Fast,
                    ImageCompression::Balanced => PngCompression::Balanced,
                    ImageCompression::Compact => PngCompression::High,
                };
                encode_png_with_compression(surface, PngOptions::default(), compression)
                    .map_err(|error| error.to_string())
            }
        }
    }

    pub(crate) fn publish_snapshot(
        &self,
        snapshot: &runeshot_app::DocumentRenderSnapshot,
    ) -> Result<PathBuf, String> {
        let output = runeshot_export::flatten_canvas(
            snapshot.background().surface(),
            snapshot.document(),
            snapshot.canvas_fill(),
        )
        .map_err(|error| error.to_string())?;
        if !output.notices.is_empty() {
            return Err(output_notice_failure(&output.notices));
        }
        self.publish(&output.surface)
    }

    pub(crate) fn publish(&self, surface: &PixelSurface) -> Result<PathBuf, String> {
        let bytes = self.encode(surface)?;
        let mut publisher = WindowsDocumentOutputPublisher;
        publisher.prepare_file_parent(&self.destination)?;
        publisher.publish_file(&self.destination, &bytes)?;
        Ok(self.destination.clone())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OutputCompletion {
    Copied {
        token: DocumentOperationToken,
    },
    Saved {
        token: DocumentOperationToken,
        destination: PathBuf,
    },
    Failed(String),
    Discarded,
    Missing,
    Mismatch,
}

#[derive(Debug, Error)]
pub(crate) enum PendingOutputError {
    #[error(
        "prepared output queue is busy: requested {requested_bytes} bytes with {items} items and {bytes} bytes pending"
    )]
    Busy {
        requested_bytes: usize,
        items: usize,
        bytes: usize,
    },
    #[error("render purpose {0:?} is not a document output")]
    UnsupportedPurpose(RenderPurpose),
}

pub(crate) struct DocumentOutputCoordinator {
    limits: PendingOutputLimits,
    pending: HashMap<ExportArtifactId, PendingDocumentOutput>,
    metrics: PendingOutputMetrics,
}

impl DocumentOutputCoordinator {
    pub(crate) fn new(limits: PendingOutputLimits) -> Self {
        Self {
            limits,
            pending: HashMap::new(),
            metrics: PendingOutputMetrics::default(),
        }
    }

    #[cfg(test)]
    pub(crate) const fn metrics(&self) -> PendingOutputMetrics {
        self.metrics
    }

    pub(crate) fn insert_result(
        &mut self,
        artifact_id: ExportArtifactId,
        result: DocumentRenderResult,
        save: Option<ImageSave>,
    ) -> Result<DocumentOperationToken, PendingOutputError> {
        let token = result.token();
        let purpose = result.purpose();
        let prepared = match result.into_output() {
            Ok(output) => match purpose {
                RenderPurpose::Preview => {
                    return Err(PendingOutputError::UnsupportedPurpose(purpose));
                }
                RenderPurpose::Copy | RenderPurpose::Save if !output.notices.is_empty() => {
                    PreparedDocumentOutput::Failed(output_notice_failure(&output.notices))
                }
                RenderPurpose::Copy => prepare_copy(output.surface),
                RenderPurpose::Save => prepare_save(
                    &output.surface,
                    save.expect("save results require output settings"),
                ),
            },
            Err(error) => PreparedDocumentOutput::Failed(error.to_string()),
        };
        let requested_bytes = prepared.bytes();
        let next_items = self.metrics.items.saturating_add(1);
        let next_bytes = self.metrics.bytes.saturating_add(requested_bytes);
        if next_items > self.limits.max_items || next_bytes > self.limits.max_bytes {
            self.metrics.rejected = self.metrics.rejected.saturating_add(1);
            return Err(PendingOutputError::Busy {
                requested_bytes,
                items: self.metrics.items,
                bytes: self.metrics.bytes,
            });
        }
        if let Some(replaced) = self
            .pending
            .insert(artifact_id, PendingDocumentOutput { token, prepared })
        {
            self.metrics.bytes -= replaced.prepared.bytes();
        } else {
            self.metrics.items += 1;
        }
        self.metrics.bytes += requested_bytes;
        self.metrics.item_high_water = self.metrics.item_high_water.max(self.metrics.items);
        self.metrics.byte_high_water = self.metrics.byte_high_water.max(self.metrics.bytes);
        Ok(token)
    }

    pub(crate) fn pending_save(&self, id: ExportArtifactId, token: DocumentOperationToken) -> bool {
        self.pending.get(&id).is_some_and(|pending| {
            pending.token == token
                && matches!(pending.prepared, PreparedDocumentOutput::Save { .. })
        })
    }

    pub(crate) fn complete<P: DocumentOutputPublisher>(
        &mut self,
        artifact_id: ExportArtifactId,
        document_id: runeshot_domain::DocumentId,
        token: DocumentOperationToken,
        ui_accepted: bool,
        registry: &DocumentRegistry,
        publisher: &mut P,
    ) -> OutputCompletion {
        self.complete_validated(
            artifact_id,
            document_id,
            token,
            ui_accepted,
            |candidate| registry.accepts(candidate),
            publisher,
        )
    }

    fn complete_validated<P, F>(
        &mut self,
        artifact_id: ExportArtifactId,
        document_id: runeshot_domain::DocumentId,
        token: DocumentOperationToken,
        ui_accepted: bool,
        mut accepts: F,
        publisher: &mut P,
    ) -> OutputCompletion
    where
        P: DocumentOutputPublisher,
        F: FnMut(DocumentOperationToken) -> bool,
    {
        let Some(pending) = self.pending.get(&artifact_id) else {
            return OutputCompletion::Missing;
        };
        if pending.token != token || token.document_id != document_id {
            return OutputCompletion::Mismatch;
        }
        let pending = self
            .pending
            .remove(&artifact_id)
            .expect("a checked pending output must remain present");
        self.metrics.items -= 1;
        self.metrics.bytes -= pending.prepared.bytes();
        if !ui_accepted || !accepts(token) {
            self.metrics.discarded = self.metrics.discarded.saturating_add(1);
            return OutputCompletion::Discarded;
        }

        let completion = match pending.prepared {
            PreparedDocumentOutput::Copy(image) => {
                // The registry check above is intentionally adjacent to the external publication.
                match publisher.publish_clipboard(&image) {
                    Ok(()) => OutputCompletion::Copied { token },
                    Err(error) => OutputCompletion::Failed(error),
                }
            }
            PreparedDocumentOutput::Save {
                destination,
                encoded,
            } => {
                if let Err(error) = publisher.prepare_file_parent(&destination) {
                    return OutputCompletion::Failed(error);
                }
                if !accepts(token) {
                    self.metrics.discarded = self.metrics.discarded.saturating_add(1);
                    return OutputCompletion::Discarded;
                }
                // No conversion or filesystem setup occurs between this second generation check
                // and atomic file publication.
                match publisher.publish_file(&destination, &encoded) {
                    Ok(()) => OutputCompletion::Saved { token, destination },
                    Err(error) => OutputCompletion::Failed(error),
                }
            }
            PreparedDocumentOutput::Failed(error) => OutputCompletion::Failed(error),
        };
        if matches!(
            completion,
            OutputCompletion::Copied { .. } | OutputCompletion::Saved { .. }
        ) {
            self.metrics.published = self.metrics.published.saturating_add(1);
        }
        completion
    }

    pub(crate) fn cancel_document(&mut self, document_id: runeshot_domain::DocumentId) -> usize {
        let before = self.pending.len();
        let mut removed_bytes = 0_usize;
        self.pending.retain(|_, pending| {
            let keep = pending.token.document_id != document_id;
            if !keep {
                removed_bytes += pending.prepared.bytes();
            }
            keep
        });
        let removed = before - self.pending.len();
        self.metrics.items -= removed;
        self.metrics.bytes -= removed_bytes;
        self.metrics.cancelled = self.metrics.cancelled.saturating_add(removed as u64);
        removed
    }
}

pub(crate) fn preview_notice_warning(notices: &[RenderNotice]) -> Option<String> {
    (!notices.is_empty()).then(|| {
        format!(
            "Preview is partial; renderer omitted: {}",
            notice_features(notices)
        )
    })
}

fn output_notice_failure(notices: &[RenderNotice]) -> String {
    format!(
        "Output blocked because renderer omitted: {}",
        notice_features(notices)
    )
}

fn notice_features(notices: &[RenderNotice]) -> String {
    notices
        .iter()
        .map(|notice| notice.feature)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(", ")
}

fn prepare_copy(surface: PixelSurface) -> PreparedDocumentOutput {
    let result = surface
        .into_format(PixelFormat::Rgba8)
        .map_err(|error| error.to_string())
        .and_then(clipboard_image);
    match result {
        Ok(image) => PreparedDocumentOutput::Copy(image),
        Err(error) => PreparedDocumentOutput::Failed(error),
    }
}

pub(crate) fn clipboard_image(surface: PixelSurface) -> Result<ClipboardImage, String> {
    let size = PixelSize::new(surface.width(), surface.height())
        .ok_or_else(|| "clipboard image is empty".to_owned())?;
    let stride =
        u32::try_from(surface.stride()).map_err(|_| "clipboard stride overflowed".to_owned())?;
    let format = match surface.format() {
        PixelFormat::Rgba8 => CapturePixelFormat::Rgba8Unorm,
        PixelFormat::Bgra8 => CapturePixelFormat::Bgra8Unorm,
    };
    ClipboardImage::new(size, format, stride, surface.into_bytes())
        .map_err(|error| error.to_string())
}

fn prepare_save(surface: &PixelSurface, save: ImageSave) -> PreparedDocumentOutput {
    match save.encode(surface) {
        Ok(encoded) => PreparedDocumentOutput::Save {
            destination: save.destination,
            encoded,
        },
        Err(error) => PreparedDocumentOutput::Failed(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use runeshot_app::{DocumentMetadata, DocumentRuntime};
    use runeshot_domain::{DipRect, DocumentId, DocumentRect};
    use runeshot_editor::{EditCommand, HistoryMerge, NodeId};
    use runeshot_export::{PixelSurface, RenderNotice, Rgba8};

    use crate::{DocumentRenderQueue, RenderQueueLimits};

    #[derive(Default)]
    struct FakePublisher {
        clipboard_calls: usize,
        prepare_calls: usize,
        file_calls: usize,
        fail_clipboard: bool,
        fail_file: bool,
        invalidate_on_prepare: Option<Arc<AtomicBool>>,
    }

    impl DocumentOutputPublisher for FakePublisher {
        fn publish_clipboard(&mut self, _: &ClipboardImage) -> Result<(), String> {
            self.clipboard_calls += 1;
            if self.fail_clipboard {
                Err("clipboard failed".to_owned())
            } else {
                Ok(())
            }
        }

        fn prepare_file_parent(&mut self, _: &Path) -> Result<(), String> {
            self.prepare_calls += 1;
            if let Some(current) = &self.invalidate_on_prepare {
                current.store(false, Ordering::SeqCst);
            }
            Ok(())
        }

        fn publish_file(&mut self, _: &Path, _: &[u8]) -> Result<(), String> {
            self.file_calls += 1;
            if self.fail_file {
                Err("file failed".to_owned())
            } else {
                Ok(())
            }
        }
    }

    fn runtime(id: DocumentId) -> DocumentRuntime {
        DocumentRuntime::new(
            id,
            PixelSurface::new(
                4,
                4,
                PixelFormat::Rgba8,
                Rgba8 {
                    red: 20,
                    green: 40,
                    blue: 60,
                    alpha: 255,
                },
            )
            .unwrap(),
            DipRect::from_xywh(0.0, 0.0, 800.0, 560.0).unwrap(),
            1.0,
        )
        .unwrap()
    }

    fn edit(runtime: &mut DocumentRuntime, inset: f64) {
        runtime
            .execute(
                EditCommand::SetCrop {
                    before: runtime.editor().document().crop(),
                    after: DocumentRect::from_xywh(
                        inset,
                        inset,
                        4.0 - inset * 2.0,
                        4.0 - inset * 2.0,
                    )
                    .unwrap(),
                },
                HistoryMerge::Never,
            )
            .unwrap();
    }

    fn open(registry: &mut DocumentRegistry, runtime: &DocumentRuntime) {
        registry
            .begin_open(runtime.id(), DocumentMetadata::new("Capture"))
            .unwrap();
        registry.mark_open(runtime.id()).unwrap();
        registry
            .apply_runtime_summary(runtime.id(), runtime.summary())
            .unwrap();
    }

    fn render(runtime: &DocumentRuntime, purpose: RenderPurpose) -> DocumentRenderResult {
        let mut queue = DocumentRenderQueue::new(RenderQueueLimits::new(4, 1024 * 1024).unwrap());
        queue.enqueue(runtime.render_snapshot(), purpose).unwrap();
        queue.process_next().unwrap()
    }

    fn coordinator() -> DocumentOutputCoordinator {
        DocumentOutputCoordinator::new(PendingOutputLimits::new(8, 1024 * 1024))
    }

    fn png_save(path: &str) -> ImageSave {
        ImageSave::new(PathBuf::from(path), &ScreenshotPreferences::default())
    }

    #[test]
    fn screenshot_formats_use_selected_compression_and_leave_the_source_unchanged() {
        let runtime = runtime(DocumentId::new());
        let surface = runtime.background().surface();
        let before = surface.bytes().to_vec();
        for compression in [
            ImageCompression::Fast,
            ImageCompression::Balanced,
            ImageCompression::Compact,
        ] {
            for (format, header) in [
                (ImageFormat::Png, b"\x89PNG".as_slice()),
                (ImageFormat::Jpeg, b"\xff\xd8".as_slice()),
            ] {
                let settings = ScreenshotPreferences {
                    format,
                    compression,
                    ..ScreenshotPreferences::default()
                };
                let save = ImageSave::new(
                    PathBuf::from("screenshot").with_extension(format.extension()),
                    &settings,
                );
                assert!(save.encode(surface).unwrap().starts_with(header));
            }
        }
        assert_eq!(surface.bytes(), before);
        assert_eq!(
            runtime.generation(),
            runeshot_app::DocumentGeneration::default()
        );
    }

    #[test]
    fn current_copy_and_save_publish_exactly_once() {
        let copy = runtime(DocumentId::new());
        let save = runtime(DocumentId::new());
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &copy);
        open(&mut registry, &save);
        let mut outputs = coordinator();
        let copy_id = ExportArtifactId::new(1);
        let save_id = ExportArtifactId::new(2);
        outputs
            .insert_result(copy_id, render(&copy, RenderPurpose::Copy), None)
            .unwrap();
        outputs
            .insert_result(
                save_id,
                render(&save, RenderPurpose::Save),
                Some(png_save("output/current.png")),
            )
            .unwrap();
        let mut publisher = FakePublisher::default();
        assert!(matches!(
            outputs.complete(
                copy_id,
                copy.id(),
                copy.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Copied { .. }
        ));
        assert!(matches!(
            outputs.complete(
                save_id,
                save.id(),
                save.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Saved { .. }
        ));
        assert_eq!(publisher.clipboard_calls, 1);
        assert_eq!(publisher.prepare_calls, 1);
        assert_eq!(publisher.file_calls, 1);
        assert_eq!(outputs.metrics().published, 2);
    }

    #[test]
    fn preview_notice_warning_is_deduplicated_and_deterministic() {
        let first = NodeId::new();
        let second = NodeId::new();
        let notices = [
            RenderNotice {
                node_id: first,
                feature: "cosmetic blur",
            },
            RenderNotice {
                node_id: second,
                feature: "arrow heads",
            },
            RenderNotice {
                node_id: second,
                feature: "cosmetic blur",
            },
        ];
        assert_eq!(
            preview_notice_warning(&notices).as_deref(),
            Some("Preview is partial; renderer omitted: arrow heads, cosmetic blur")
        );
        assert_eq!(preview_notice_warning(&[]), None);
    }

    #[test]
    fn copy_and_save_notices_fail_closed_without_publication_or_savepoint_change() {
        let mut runtime = runtime(DocumentId::new());
        edit(&mut runtime, 1.0);
        let partial_render = |purpose| {
            render(&runtime, purpose).with_notice(RenderNotice {
                node_id: NodeId::new(),
                feature: "synthetic unsupported feature",
            })
        };
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &runtime);
        let token = runtime.operation_token();
        let mut outputs = coordinator();
        outputs
            .insert_result(
                ExportArtifactId::new(1),
                partial_render(RenderPurpose::Copy),
                None,
            )
            .unwrap();
        outputs
            .insert_result(
                ExportArtifactId::new(2),
                partial_render(RenderPurpose::Save),
                Some(png_save("output/blocked.png")),
            )
            .unwrap();

        let mut publisher = FakePublisher::default();
        for artifact in [ExportArtifactId::new(1), ExportArtifactId::new(2)] {
            assert_eq!(
                outputs.complete(
                    artifact,
                    runtime.id(),
                    token,
                    true,
                    &registry,
                    &mut publisher,
                ),
                OutputCompletion::Failed(
                    "Output blocked because renderer omitted: synthetic unsupported feature"
                        .to_owned()
                )
            );
        }
        assert_eq!(publisher.clipboard_calls, 0);
        assert_eq!(publisher.prepare_calls, 0);
        assert_eq!(publisher.file_calls, 0);
        assert_eq!(outputs.metrics().published, 0);
        assert!(runtime.is_dirty());
        assert_eq!(runtime.operation_token(), token);
    }

    #[test]
    fn save_rechecks_generation_after_parent_preparation_before_publication() {
        let runtime = runtime(DocumentId::new());
        let mut outputs = coordinator();
        let artifact = ExportArtifactId::new(1);
        outputs
            .insert_result(
                artifact,
                render(&runtime, RenderPurpose::Save),
                Some(png_save("output/raced.png")),
            )
            .unwrap();
        let registry_current = Arc::new(AtomicBool::new(true));
        let mut publisher = FakePublisher {
            invalidate_on_prepare: Some(Arc::clone(&registry_current)),
            ..FakePublisher::default()
        };
        assert_eq!(
            outputs.complete_validated(
                artifact,
                runtime.id(),
                runtime.operation_token(),
                true,
                |_| registry_current.load(Ordering::SeqCst),
                &mut publisher,
            ),
            OutputCompletion::Discarded
        );
        assert_eq!(publisher.prepare_calls, 1);
        assert_eq!(publisher.file_calls, 0);
        assert_eq!(outputs.metrics().published, 0);
        assert_eq!(outputs.metrics().discarded, 1);
    }

    #[test]
    fn stale_registry_ui_rejection_and_close_never_publish() {
        let mut runtime = runtime(DocumentId::new());
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &runtime);
        let stale_token = runtime.operation_token();
        let mut outputs = coordinator();
        for id in 1..=4 {
            outputs
                .insert_result(
                    ExportArtifactId::new(id),
                    render(&runtime, RenderPurpose::Copy),
                    None,
                )
                .unwrap();
        }
        edit(&mut runtime, 0.5);
        registry
            .apply_runtime_summary(runtime.id(), runtime.summary())
            .unwrap();
        let mut publisher = FakePublisher::default();
        assert_eq!(
            outputs.complete(
                ExportArtifactId::new(1),
                runtime.id(),
                stale_token,
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Discarded
        );
        assert_eq!(
            outputs.complete(
                ExportArtifactId::new(2),
                runtime.id(),
                stale_token,
                false,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Discarded
        );
        registry.begin_close(runtime.id());
        assert_eq!(
            outputs.complete(
                ExportArtifactId::new(3),
                runtime.id(),
                stale_token,
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Discarded
        );
        registry.finish_close(runtime.id()).unwrap();
        assert_eq!(
            outputs.complete(
                ExportArtifactId::new(4),
                runtime.id(),
                stale_token,
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Discarded
        );
        assert_eq!(publisher.clipboard_calls, 0);
    }

    #[test]
    fn cross_route_mismatch_preserves_pending_for_the_correct_decision() {
        let runtime = runtime(DocumentId::new());
        let other = DocumentId::new();
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &runtime);
        let mut outputs = coordinator();
        let artifact = ExportArtifactId::new(1);
        outputs
            .insert_result(artifact, render(&runtime, RenderPurpose::Copy), None)
            .unwrap();
        let mut publisher = FakePublisher::default();
        assert_eq!(
            outputs.complete(
                artifact,
                other,
                runtime.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Mismatch
        );
        assert_eq!(outputs.metrics().items, 1);
        assert!(matches!(
            outputs.complete(
                artifact,
                runtime.id(),
                runtime.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Copied { .. }
        ));
        assert_eq!(publisher.clipboard_calls, 1);
    }

    #[test]
    fn failed_atomic_save_does_not_mark_the_document_saved() {
        let mut runtime = runtime(DocumentId::new());
        edit(&mut runtime, 1.0);
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &runtime);
        let mut outputs = coordinator();
        let artifact = ExportArtifactId::new(1);
        outputs
            .insert_result(
                artifact,
                render(&runtime, RenderPurpose::Save),
                Some(png_save("output/failing.png")),
            )
            .unwrap();
        let mut publisher = FakePublisher {
            fail_file: true,
            ..FakePublisher::default()
        };
        assert_eq!(
            outputs.complete(
                artifact,
                runtime.id(),
                runtime.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Failed("file failed".to_owned())
        );
        assert_eq!(publisher.prepare_calls, 1);
        assert_eq!(publisher.file_calls, 1);
        assert_eq!(outputs.metrics().published, 0);
        assert!(runtime.summary().is_dirty());
    }

    #[test]
    fn pending_item_limit_and_document_cancellation_are_exact_across_three_documents() {
        let docs = [
            runtime(DocumentId::new()),
            runtime(DocumentId::new()),
            runtime(DocumentId::new()),
        ];
        let first_result = render(&docs[0], RenderPurpose::Copy);
        let mut outputs = DocumentOutputCoordinator::new(PendingOutputLimits::new(2, usize::MAX));
        outputs
            .insert_result(ExportArtifactId::new(1), first_result, None)
            .unwrap();
        outputs
            .insert_result(
                ExportArtifactId::new(2),
                render(&docs[1], RenderPurpose::Copy),
                None,
            )
            .unwrap();
        assert!(matches!(
            outputs.insert_result(
                ExportArtifactId::new(3),
                render(&docs[2], RenderPurpose::Copy),
                None,
            ),
            Err(PendingOutputError::Busy { .. })
        ));
        assert_eq!(outputs.cancel_document(docs[1].id()), 1);
        assert_eq!(outputs.metrics().items, 1);
        assert_eq!(outputs.metrics().cancelled, 1);
        assert_eq!(outputs.cancel_document(docs[2].id()), 0);
    }

    #[test]
    fn pending_byte_limit_is_independent_from_item_capacity() {
        let first = runtime(DocumentId::new());
        let second = runtime(DocumentId::new());
        let surface_bytes = 4_usize * 4 * 4;
        let mut outputs =
            DocumentOutputCoordinator::new(PendingOutputLimits::new(3, surface_bytes));
        outputs
            .insert_result(
                ExportArtifactId::new(1),
                render(&first, RenderPurpose::Copy),
                None,
            )
            .unwrap();
        assert!(matches!(
            outputs.insert_result(
                ExportArtifactId::new(2),
                render(&second, RenderPurpose::Copy),
                None,
            ),
            Err(PendingOutputError::Busy {
                requested_bytes,
                items: 1,
                bytes,
            }) if requested_bytes == surface_bytes && bytes == surface_bytes
        ));
        assert_eq!(outputs.metrics().items, 1);
        assert_eq!(outputs.metrics().bytes, surface_bytes);
        assert_eq!(outputs.metrics().rejected, 1);
    }

    #[test]
    fn busy_and_failed_document_output_do_not_block_a_sibling_publication() {
        let first = runtime(DocumentId::new());
        let sibling = runtime(DocumentId::new());
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &first);
        open(&mut registry, &sibling);
        let mut outputs = DocumentOutputCoordinator::new(PendingOutputLimits::new(1, usize::MAX));
        outputs
            .insert_result(
                ExportArtifactId::new(1),
                render(&first, RenderPurpose::Copy),
                None,
            )
            .unwrap();
        assert!(matches!(
            outputs.insert_result(
                ExportArtifactId::new(2),
                render(&first, RenderPurpose::Copy),
                None,
            ),
            Err(PendingOutputError::Busy { .. })
        ));

        let mut publisher = FakePublisher {
            fail_clipboard: true,
            ..FakePublisher::default()
        };
        assert_eq!(
            outputs.complete(
                ExportArtifactId::new(1),
                first.id(),
                first.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Failed("clipboard failed".to_owned())
        );
        publisher.fail_clipboard = false;
        outputs
            .insert_result(
                ExportArtifactId::new(3),
                render(&sibling, RenderPurpose::Copy),
                None,
            )
            .unwrap();
        assert!(matches!(
            outputs.complete(
                ExportArtifactId::new(3),
                sibling.id(),
                sibling.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Copied { .. }
        ));
        assert_eq!(publisher.clipboard_calls, 2);
        assert_eq!(outputs.metrics().rejected, 1);
        assert_eq!(outputs.metrics().published, 1);
    }

    #[test]
    fn cancelled_output_ignores_a_late_authorization_decision() {
        let runtime = runtime(DocumentId::new());
        let mut registry = DocumentRegistry::default();
        open(&mut registry, &runtime);
        let mut outputs = coordinator();
        let artifact = ExportArtifactId::new(1);
        outputs
            .insert_result(artifact, render(&runtime, RenderPurpose::Copy), None)
            .unwrap();
        assert_eq!(outputs.cancel_document(runtime.id()), 1);
        let mut publisher = FakePublisher::default();
        assert_eq!(
            outputs.complete(
                artifact,
                runtime.id(),
                runtime.operation_token(),
                true,
                &registry,
                &mut publisher,
            ),
            OutputCompletion::Missing
        );
        assert_eq!(publisher.clipboard_calls, 0);
        assert_eq!(publisher.file_calls, 0);
    }
}
