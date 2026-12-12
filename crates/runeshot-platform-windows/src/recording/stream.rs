//! WGC owns two source buffers. The worker copies only the selected pixels to one reusable GPU
//! texture, releases the WGC frame, then encodes independently of the compositor's cadence.

use std::cell::Cell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ::windows::Foundation::TypedEventHandler;
use ::windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use ::windows::Graphics::DirectX::DirectXPixelFormat;
use ::windows::Graphics::SizeInt32;
use ::windows::Win32::Foundation::E_POINTER;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_TEXTURE2D_DESC, ID3D11DeviceContext, ID3D11Texture2D,
};
use ::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use ::windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use ::windows::core::{IInspectable, Interface};

use crate::capture_border::{apply_borderless_capture, request_borderless_capture};
use crate::still_capture::{
    NativeCaptureTarget,
    native::{DeviceBundle, create_capture_item},
};

use super::{Crop, WindowsRecordingError, windows_result};

pub(super) struct Stream {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: Option<i64>,
    closed_token: Option<i64>,
    frame_pending: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    size: SizeInt32,
    pub(super) crop: Crop,
    borderless_applied: Cell<bool>,
}

impl Stream {
    pub(super) fn prepare(
        target: NativeCaptureTarget,
        crop: Option<Crop>,
        devices: &DeviceBundle,
        cursor_visible: bool,
    ) -> Result<Self, WindowsRecordingError> {
        if !windows_result(
            "query capture support",
            GraphicsCaptureSession::IsSupported(),
        )? {
            return Err(WindowsRecordingError::new(
                "start capture stream",
                "Windows Graphics Capture is unavailable",
            ));
        }
        let item = create_capture_item(target).map_err(|error| {
            WindowsRecordingError::new("open capture target", error.to_string())
        })?;
        let size = windows_result("read capture size", item.Size())?;
        let width = u32::try_from(size.Width).unwrap_or_default();
        let height = u32::try_from(size.Height).unwrap_or_default();
        let crop = crop
            .unwrap_or(Crop {
                x: 0,
                y: 0,
                width,
                height,
            })
            .for_encoder()?;
        if width > 8192
            || height > 8192
            || u64::from(width) * u64::from(height) > 8192 * 4608
            || crop
                .x
                .checked_add(crop.width)
                .is_none_or(|edge| edge > width)
            || crop
                .y
                .checked_add(crop.height)
                .is_none_or(|edge| edge > height)
        {
            return Err(WindowsRecordingError::new(
                "validate capture size",
                "the source is too large or the selected rectangle is outside the live target",
            ));
        }
        let pool = windows_result(
            "create WGC frame pool",
            Direct3D11CaptureFramePool::CreateFreeThreaded(
                &devices.winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            ),
        )?;
        let session = windows_result("create WGC session", pool.CreateCaptureSession(&item))?;
        request_borderless_capture();
        let mut stream = Self {
            item,
            pool,
            session,
            frame_token: None,
            closed_token: None,
            frame_pending: Arc::new(AtomicBool::new(false)),
            closed: Arc::new(AtomicBool::new(false)),
            size,
            crop,
            borderless_applied: Cell::new(false),
        };
        if !cursor_visible {
            windows_result(
                "disable captured cursor",
                stream.session.SetIsCursorCaptureEnabled(false),
            )?;
        }
        let frame_pending = Arc::clone(&stream.frame_pending);
        let frame_handler =
            TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |_, _| {
                frame_pending.store(true, Ordering::Release);
                Ok(())
            });
        stream.frame_token = Some(windows_result(
            "observe WGC frame arrival",
            stream.pool.FrameArrived(&frame_handler),
        )?);
        let closed = Arc::clone(&stream.closed);
        let handler = TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
            closed.store(true, Ordering::Release);
            Ok(())
        });
        stream.closed_token = Some(windows_result(
            "observe capture-target closure",
            stream.item.Closed(&handler),
        )?);
        Ok(stream)
    }

    pub(super) fn start(&self) -> Result<(), WindowsRecordingError> {
        self.check_open()?;
        self.update_capture_border();
        windows_result("start WGC streaming", self.session.StartCapture())
    }

    fn update_capture_border(&self) {
        if !self.borderless_applied.get() {
            self.borderless_applied
                .set(apply_borderless_capture(&self.session));
        }
    }

    pub(super) fn check_open(&self) -> Result<(), WindowsRecordingError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(WindowsRecordingError::new(
                "capture frame",
                "the recording target closed",
            ));
        }
        Ok(())
    }

    fn latest_frame(&self) -> Result<Option<Frame>, WindowsRecordingError> {
        self.check_open()?;
        self.update_capture_border();
        if !self.frame_pending.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        let mut latest = None;
        // An empty pool returns a successful null ABI result, represented as an Err by the
        // non-null windows-rs wrapper. Accept both its success HRESULT and E_POINTER.
        // Bound the drain even if the producer fills a just-released slot during this pass.
        for _ in 0..2 {
            match self.pool.TryGetNextFrame() {
                Ok(frame) => latest = Some(Frame(frame)),
                Err(error) if error.code().is_ok() || error.code() == E_POINTER => break,
                Err(error) => {
                    return Err(WindowsRecordingError::new(
                        "receive WGC frame",
                        error.to_string(),
                    ));
                }
            }
        }
        Ok(latest)
    }

    pub(super) fn discard_waiting_frames(&self) -> Result<(), WindowsRecordingError> {
        self.latest_frame().map(drop)
    }

    pub(super) fn copy_latest(
        &self,
        context: &ID3D11DeviceContext,
        destination: &ID3D11Texture2D,
    ) -> Result<bool, WindowsRecordingError> {
        let Some(frame) = self.latest_frame()? else {
            return Ok(false);
        };
        let size = windows_result("read WGC frame size", frame.0.ContentSize())?;
        if size != self.size {
            return Err(WindowsRecordingError::new(
                "capture frame",
                "the recording target changed size",
            ));
        }
        let surface = windows_result("get WGC frame surface", frame.0.Surface())?;
        let access = windows_result(
            "access WGC DXGI surface",
            surface.cast::<IDirect3DDxgiInterfaceAccess>(),
        )?;
        // SAFETY: the surface and frame remain alive through the GPU copy. GetInterface returns
        // an owned reference to its texture, with D3D11 serialization enabled on the device.
        let texture = windows_result("get WGC BGRA texture", unsafe {
            access.GetInterface::<ID3D11Texture2D>()
        })?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the descriptor is writable storage for the duration of the call.
        unsafe { texture.GetDesc(&raw mut desc) };
        let right = self.crop.x + self.crop.width;
        let bottom = self.crop.y + self.crop.height;
        if desc.Width < right || desc.Height < bottom || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(WindowsRecordingError::new(
                "capture frame",
                "unexpected WGC texture layout",
            ));
        }
        let source = D3D11_BOX {
            left: self.crop.x,
            top: self.crop.y,
            front: 0,
            right,
            bottom,
            back: 1,
        };
        // SAFETY: the formats match and the selected rectangle was validated against both the
        // content size and the texture. The owned destination is exactly this region's size.
        unsafe {
            context.CopySubresourceRegion(
                destination,
                0,
                0,
                0,
                0,
                &texture,
                0,
                Some(&raw const source),
            );
        };
        Ok(true)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(token) = self.frame_token {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        if let Some(token) = self.closed_token {
            let _ = self.item.RemoveClosed(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct Frame(Direct3D11CaptureFrame);

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}
