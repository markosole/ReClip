use thiserror::Error;

use crate::{
    Effect, ExportArtifactId, OperationId, RecordingRequest, SaveRequest, SnapshotRequest,
    StillSource,
};
use runeshot_domain::CountdownDuration;

#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("operation {operation:?} failed: {message}")]
pub struct PortError {
    pub operation: OperationId,
    pub message: String,
}

impl PortError {
    pub fn new(operation: OperationId, message: impl Into<String>) -> Self {
        Self {
            operation,
            message: message.into(),
        }
    }
}

pub trait InventoryPort {
    fn refresh_inventory(&mut self, operation: OperationId) -> Result<(), PortError>;
}

pub trait CapturePort {
    fn capture_snapshot(
        &mut self,
        operation: OperationId,
        request: &SnapshotRequest,
    ) -> Result<(), PortError>;

    fn cancel_capture(&mut self, operation: OperationId) -> Result<(), PortError>;

    fn prepare_recording(
        &mut self,
        operation: OperationId,
        request: &RecordingRequest,
    ) -> Result<(), PortError>;

    fn start_recording(&mut self, operation: OperationId) -> Result<(), PortError>;

    fn pause_recording(&mut self, operation: OperationId) -> Result<(), PortError>;

    fn resume_recording(&mut self, operation: OperationId) -> Result<(), PortError>;

    fn finalize_recording(&mut self, operation: OperationId) -> Result<(), PortError>;

    fn cancel_recording(&mut self, operation: OperationId) -> Result<(), PortError>;
}

pub trait ExportPort {
    fn render_export(
        &mut self,
        operation: OperationId,
        source: StillSource,
    ) -> Result<(), PortError>;

    fn cancel_export(&mut self, operation: OperationId) -> Result<(), PortError>;
}

pub trait ClipboardPort {
    fn write_clipboard(
        &mut self,
        operation: OperationId,
        artifact: ExportArtifactId,
    ) -> Result<(), PortError>;
}

pub trait SavePort {
    fn save_artifact(
        &mut self,
        operation: OperationId,
        artifact: ExportArtifactId,
        request: &SaveRequest,
    ) -> Result<(), PortError>;
}

pub trait ClockPort {
    fn start_countdown(
        &mut self,
        operation: OperationId,
        duration: CountdownDuration,
    ) -> Result<(), PortError>;

    fn cancel_countdown(&mut self, operation: OperationId) -> Result<(), PortError>;
}

pub trait Ports:
    InventoryPort + CapturePort + ExportPort + ClipboardPort + SavePort + ClockPort
{
}

impl<T> Ports for T where
    T: InventoryPort + CapturePort + ExportPort + ClipboardPort + SavePort + ClockPort
{
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectDisposition {
    Service,
    Ui,
}

pub fn execute_effect<P: Ports>(
    ports: &mut P,
    effect: &Effect,
) -> Result<EffectDisposition, PortError> {
    match effect {
        Effect::RefreshInventory { operation } => ports.refresh_inventory(*operation)?,
        Effect::CaptureSnapshot { operation, request } => {
            ports.capture_snapshot(*operation, request)?;
        }
        Effect::CancelCapture { operation } => ports.cancel_capture(*operation)?,
        Effect::RenderExport { operation, source } => {
            ports.render_export(*operation, *source)?;
        }
        Effect::CancelExport { operation } => ports.cancel_export(*operation)?,
        Effect::WriteClipboard {
            operation,
            artifact,
        } => ports.write_clipboard(*operation, *artifact)?,
        Effect::SaveArtifact {
            operation,
            artifact,
            request,
        } => ports.save_artifact(*operation, *artifact, request)?,
        Effect::PrepareRecording { operation, request } => {
            ports.prepare_recording(*operation, request)?;
        }
        Effect::StartCountdown {
            operation,
            duration,
        } => ports.start_countdown(*operation, *duration)?,
        Effect::CancelCountdown { operation } => ports.cancel_countdown(*operation)?,
        Effect::StartRecording { operation } => ports.start_recording(*operation)?,
        Effect::PauseRecording { operation } => ports.pause_recording(*operation)?,
        Effect::ResumeRecording { operation } => ports.resume_recording(*operation)?,
        Effect::FinalizeRecording { operation } => ports.finalize_recording(*operation)?,
        Effect::CancelRecording { operation } => ports.cancel_recording(*operation)?,
        Effect::Ui(_) => return Ok(EffectDisposition::Ui),
    }

    Ok(EffectDisposition::Service)
}
