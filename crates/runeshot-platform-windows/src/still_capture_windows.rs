//! Windows Graphics Capture and D3D11 implementation.
//!
//! # Unsafe boundary
//!
//! This module contains the one-shot capture FFI and shared WGC/D3D setup. Native target values come
//! from the immediately preceding inventory snapshot. Before a window target
//! is used, its live process/thread identity is checked to reject stale or
//! recycled `HWND` values. COM interface constructors own returned references.
//! D3D descriptors and out-pointers are initialized writable allocations.
//! Mapped texture memory is read only while the mapping guard is alive, within
//! the validated row pitch and content dimensions, then unconditionally
//! unmapped. No native handle, pointer, or COM/D3D object crosses the public API.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use runeshot_capture::{PhysicalRect, PixelSize};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{E_POINTER, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
use windows::core::{Error as WindowsError, IInspectable, Interface};

use super::{
    CapturedImage, NativeCaptureTarget, StillCaptureError, StillCaptureErrorKind,
    validate_bgra_layout,
};
use crate::capture_border::{apply_borderless_capture, request_borderless_capture};

const E_ACCESS_DENIED: i32 = -2_147_024_891;
const E_NO_INTERFACE: i32 = -2_147_467_262;
const E_NOT_IMPLEMENTED: i32 = -2_147_467_263;
const REGDB_E_CLASS_NOT_REGISTERED: i32 = -2_147_221_164;
const RO_E_CLOSED: i32 = -2_147_483_629;
const DXGI_ERROR_DEVICE_REMOVED: i32 = -2_005_270_523;
const DXGI_ERROR_DEVICE_HUNG: i32 = -2_005_270_522;
const DXGI_ERROR_DEVICE_RESET: i32 = -2_005_270_521;

pub(super) fn capture(
    target: NativeCaptureTarget,
    timeout: Duration,
    cursor_visible: bool,
) -> Result<CapturedImage, StillCaptureError> {
    let window_target = matches!(target, NativeCaptureTarget::Window { .. });
    let _apartment = RoApartment::initialize()?;

    let supported = GraphicsCaptureSession::IsSupported().map_err(|error| {
        windows_error(
            StillCaptureErrorKind::Unsupported,
            "query WGC support",
            &error,
        )
    })?;
    if !supported {
        return Err(StillCaptureError::new(
            StillCaptureErrorKind::Unsupported,
            "query WGC support",
            "Windows Graphics Capture is not supported on this system",
        ));
    }

    let item = create_capture_item(target)?;
    let initial_size = checked_size(item.Size().map_err(|error| {
        windows_error(
            StillCaptureErrorKind::TargetClosed,
            "read capture target size",
            &error,
        )
    })?)?;
    let devices = create_devices()?;

    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &devices.winrt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        windows::Graphics::SizeInt32 {
            Width: i32::try_from(initial_size.width())
                .map_err(|_| invalid_frame("initial frame width exceeds the WinRT size range"))?,
            Height: i32::try_from(initial_size.height())
                .map_err(|_| invalid_frame("initial frame height exceeds the WinRT size range"))?,
        },
    )
    .map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "create free-threaded WGC frame pool",
            &error,
        )
    })?;

    let (sender, receiver) = mpsc::sync_channel(2);
    let mut lifetime = CaptureLifetime::new(item, frame_pool);
    lifetime.frame_token = Some(register_frame_handler(
        &lifetime.frame_pool,
        sender.clone(),
    )?);
    lifetime.closed_token = Some(register_closed_handler(&lifetime.item, sender)?);
    let session = lifetime
        .frame_pool
        .CreateCaptureSession(&lifetime.item)
        .map_err(|error| {
            windows_error(
                StillCaptureErrorKind::PlatformFailure,
                "create WGC capture session",
                &error,
            )
        })?;
    lifetime.session = Some(session);
    let Some(session) = lifetime.session.as_ref() else {
        return Err(StillCaptureError::new(
            StillCaptureErrorKind::PlatformFailure,
            "retain WGC capture session",
            "internal session ownership invariant failed",
        ));
    };

    if !cursor_visible {
        session.SetIsCursorCaptureEnabled(false).map_err(|error| {
            windows_error(
                StillCaptureErrorKind::Unsupported,
                "disable captured cursor",
                &error,
            )
        })?;
    }

    if window_target {
        request_borderless_capture();
        apply_borderless_capture(session);
    }
    session.StartCapture().map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "start WGC capture session",
            &error,
        )
    })?;

    receive_first_frame(&receiver, timeout, &devices)
}

fn receive_first_frame(
    receiver: &mpsc::Receiver<FrameSignal>,
    timeout: Duration,
    devices: &DeviceBundle,
) -> Result<CapturedImage, StillCaptureError> {
    let started = Instant::now();
    let mut invalid_frames = 0_u64;
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(frame_timeout(timeout, invalid_frames));
        }
        match receiver.recv_timeout(remaining) {
            Ok(FrameSignal::Frame(frame)) => {
                match read_frame(&devices.d3d, &devices.context, frame) {
                    Ok(image) => return Ok(image),
                    Err(error) if error.kind() == StillCaptureErrorKind::InvalidFrame => {
                        invalid_frames = invalid_frames.saturating_add(1);
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(FrameSignal::Closed) => {
                return Err(StillCaptureError::new(
                    StillCaptureErrorKind::TargetClosed,
                    "wait for first valid WGC frame",
                    "capture target closed before a valid frame arrived",
                ));
            }
            Ok(FrameSignal::CallbackError { code, message }) => {
                return Err(coded_error(
                    StillCaptureErrorKind::PlatformFailure,
                    "receive WGC frame",
                    code,
                    message,
                ));
            }
            Err(RecvTimeoutError::Timeout) => {
                return Err(frame_timeout(timeout, invalid_frames));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(StillCaptureError::new(
                    StillCaptureErrorKind::PlatformFailure,
                    "wait for first valid WGC frame",
                    "WGC callbacks disconnected before producing a valid frame",
                ));
            }
        }
    }
}

fn frame_timeout(timeout: Duration, invalid_frames: u64) -> StillCaptureError {
    StillCaptureError::new(
        StillCaptureErrorKind::TimedOut,
        "wait for first valid WGC frame",
        format!("no valid frame arrived within {timeout:?} ({invalid_frames} invalid frames)"),
    )
}

pub(crate) struct RoApartment;

impl RoApartment {
    pub(crate) fn initialize() -> Result<Self, StillCaptureError> {
        // SAFETY: this is the first apartment initialization on the dedicated
        // worker thread. A successful call, including S_FALSE, is balanced by
        // exactly one `RoUninitialize` in `Drop` on this same thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| {
            windows_error(
                StillCaptureErrorKind::PlatformFailure,
                "initialize WGC worker apartment",
                &error,
            )
        })?;
        Ok(Self)
    }
}

impl Drop for RoApartment {
    fn drop(&mut self) {
        // SAFETY: paired with this instance's successful `RoInitialize` and
        // dropped on the same dedicated worker thread.
        unsafe { RoUninitialize() };
    }
}

pub(crate) fn create_capture_item(
    target: NativeCaptureTarget,
) -> Result<GraphicsCaptureItem, StillCaptureError> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(|error| {
            windows_error(
                StillCaptureErrorKind::Unsupported,
                "load WGC capture item factory",
                &error,
            )
        })?;

    match target {
        NativeCaptureTarget::Display {
            raw,
            device_name,
            bounds,
        } => {
            let monitor = HMONITOR(raw as *mut c_void);
            validate_monitor_identity(monitor, &device_name, bounds)?;
            // SAFETY: the monitor's live device name and bounds were just
            // checked against the supplied inventory snapshot. The interop call
            // validates any race with topology changes and returns an owned COM
            // reference or an HRESULT.
            unsafe { interop.CreateForMonitor::<GraphicsCaptureItem>(monitor) }.map_err(|error| {
                windows_error(
                    StillCaptureErrorKind::TargetNotFound,
                    "create WGC item for monitor",
                    &error,
                )
            })
        }
        NativeCaptureTarget::Window {
            raw,
            process_id,
            thread_id,
        } => {
            let window = HWND(raw as *mut c_void);
            validate_window_identity(window, process_id, thread_id)?;
            // SAFETY: liveness and process/thread identity were just checked.
            // CreateForWindow owns the resulting interface and reports races
            // with destruction as a failure rather than retaining the HWND.
            unsafe { interop.CreateForWindow::<GraphicsCaptureItem>(window) }.map_err(|error| {
                windows_error(
                    StillCaptureErrorKind::TargetClosed,
                    "create WGC item for window",
                    &error,
                )
            })
        }
    }
}

pub(super) fn validate_monitor_identity(
    monitor: HMONITOR,
    expected_device_name: &str,
    expected_bounds: PhysicalRect,
) -> Result<(), StillCaptureError> {
    if monitor.is_invalid() {
        return Err(target_not_found("monitor handle is null"));
    }

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>())
        .map_err(|_| target_not_found("monitor information size exceeds Win32 range"))?;
    // SAFETY: `MONITORINFOEXW` begins with `MONITORINFO` by Win32 contract,
    // and cbSize advertises the full writable allocation. GetMonitorInfoW
    // validates the scalar monitor handle and fails for a stale handle.
    let live = unsafe {
        GetMonitorInfoW(
            monitor,
            (&raw mut info)
                .cast::<MONITORINFOEXW>()
                .cast::<MONITORINFO>(),
        )
        .as_bool()
    };
    if !live {
        return Err(target_not_found("monitor no longer exists"));
    }

    let live_device_name = wide_string(&info.szDevice);
    let live_bounds = physical_rect(info.monitorInfo.rcMonitor)
        .ok_or_else(|| target_not_found("monitor returned invalid live bounds"))?;
    if live_device_name != expected_device_name || live_bounds != expected_bounds {
        return Err(target_not_found(
            "monitor identity changed since the inventory snapshot",
        ));
    }
    Ok(())
}

fn validate_window_identity(
    window: HWND,
    expected_process_id: u32,
    expected_thread_id: u32,
) -> Result<(), StillCaptureError> {
    // SAFETY: `IsWindow` and `GetWindowThreadProcessId` only inspect this
    // caller-owned scalar handle and write to the valid process-id out pointer.
    if !unsafe { IsWindow(Some(window)) }.as_bool() {
        return Err(target_not_found("window no longer exists"));
    }
    let mut process_id = 0;
    // SAFETY: `process_id` is a writable u32 for the duration of the call.
    let thread_id = unsafe { GetWindowThreadProcessId(window, Some(&raw mut process_id)) };
    if process_id != expected_process_id || thread_id != expected_thread_id {
        return Err(target_not_found(
            "window identity changed since the inventory snapshot",
        ));
    }
    Ok(())
}

fn physical_rect(rect: windows::Win32::Foundation::RECT) -> Option<PhysicalRect> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    PhysicalRect::new(
        rect.left,
        rect.top,
        u32::try_from(width).ok()?,
        u32::try_from(height).ok()?,
    )
}

fn wide_string(buffer: &[u16]) -> String {
    let length = buffer
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

pub(crate) struct DeviceBundle {
    pub(crate) d3d: ID3D11Device,
    pub(crate) context: ID3D11DeviceContext,
    pub(crate) winrt: IDirect3DDevice,
}

fn create_devices() -> Result<DeviceBundle, StillCaptureError> {
    match create_d3d_device(D3D_DRIVER_TYPE_HARDWARE) {
        Ok(devices) => Ok(devices),
        Err(hardware_error) => create_d3d_device(D3D_DRIVER_TYPE_WARP).map_err(|warp_error| {
            StillCaptureError::new(
                StillCaptureErrorKind::DeviceLost,
                "create BGRA-capable D3D11 device",
                format!("hardware failed ({hardware_error}); WARP failed ({warp_error})"),
            )
        }),
    }
}

fn create_d3d_device(driver_type: D3D_DRIVER_TYPE) -> Result<DeviceBundle, WindowsError> {
    create_d3d_device_with_flags(driver_type, D3D11_CREATE_DEVICE_BGRA_SUPPORT)
}

pub(crate) fn create_d3d_device_with_flags(
    driver_type: D3D_DRIVER_TYPE,
    flags: windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_FLAG,
) -> Result<DeviceBundle, WindowsError> {
    let mut d3d = None;
    let mut context = None;
    // SAFETY: all output pointers reference initialized `Option` storage. The
    // null adapter/software module combination is required for hardware/WARP
    // driver selection, and BGRA support is required by WGC interop.
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            driver_type,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut d3d),
            None,
            Some(&raw mut context),
        )
    }?;
    let d3d = d3d.ok_or_else(|| WindowsError::from_hresult(E_POINTER))?;
    let context = context.ok_or_else(|| WindowsError::from_hresult(E_POINTER))?;
    let dxgi: IDXGIDevice = d3d.cast()?;
    // SAFETY: `dxgi` is an owned IDXGIDevice created with BGRA support. The
    // function returns a separately owned WinRT device reference.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }?;
    let winrt = inspectable.cast::<IDirect3DDevice>()?;

    Ok(DeviceBundle {
        d3d,
        context,
        winrt,
    })
}

enum FrameSignal {
    Frame(Direct3D11CaptureFrame),
    Closed,
    CallbackError { code: i32, message: String },
}

fn register_frame_handler(
    frame_pool: &Direct3D11CaptureFramePool,
    sender: SyncSender<FrameSignal>,
) -> Result<i64, StillCaptureError> {
    let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
        move |sender_pool, _| {
            let signal = match sender_pool
                .ok()
                .and_then(Direct3D11CaptureFramePool::TryGetNextFrame)
            {
                Ok(frame) => FrameSignal::Frame(frame),
                Err(error) => FrameSignal::CallbackError {
                    code: error.code().0,
                    message: error.to_string(),
                },
            };
            send_first(&sender, signal);
            Ok(())
        },
    );
    frame_pool.FrameArrived(&handler).map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "register WGC frame callback",
            &error,
        )
    })
}

fn register_closed_handler(
    item: &GraphicsCaptureItem,
    sender: SyncSender<FrameSignal>,
) -> Result<i64, StillCaptureError> {
    let handler = TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
        send_first(&sender, FrameSignal::Closed);
        Ok(())
    });
    item.Closed(&handler).map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "register WGC target-closed callback",
            &error,
        )
    })
}

fn send_first(sender: &SyncSender<FrameSignal>, signal: FrameSignal) {
    match sender.try_send(signal) {
        Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
    }
}

struct CaptureLifetime {
    item: GraphicsCaptureItem,
    frame_pool: Direct3D11CaptureFramePool,
    session: Option<GraphicsCaptureSession>,
    frame_token: Option<i64>,
    closed_token: Option<i64>,
}

impl CaptureLifetime {
    const fn new(item: GraphicsCaptureItem, frame_pool: Direct3D11CaptureFramePool) -> Self {
        Self {
            item,
            frame_pool,
            session: None,
            frame_token: None,
            closed_token: None,
        }
    }
}

impl Drop for CaptureLifetime {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            let _ = session.Close();
        }
        if let Some(frame_token) = self.frame_token {
            let _ = self.frame_pool.RemoveFrameArrived(frame_token);
        }
        if let Some(closed_token) = self.closed_token {
            let _ = self.item.RemoveClosed(closed_token);
        }
        let _ = self.frame_pool.Close();
    }
}

struct FrameGuard(Direct3D11CaptureFrame);

impl Drop for FrameGuard {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn read_frame(
    d3d: &ID3D11Device,
    context: &ID3D11DeviceContext,
    frame: Direct3D11CaptureFrame,
) -> Result<CapturedImage, StillCaptureError> {
    let frame = FrameGuard(frame);
    let content_size = checked_size(frame.0.ContentSize().map_err(|error| {
        windows_error(
            StillCaptureErrorKind::TargetClosed,
            "read WGC frame content size",
            &error,
        )
    })?)?;
    let surface = frame.0.Surface().map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "read WGC frame surface",
            &error,
        )
    })?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "open WGC surface interop",
            &error,
        )
    })?;
    // SAFETY: the surface is alive through `access`; GetInterface returns an
    // owned reference to its D3D11 texture implementation.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(|error| {
        windows_error(
            StillCaptureErrorKind::PlatformFailure,
            "open WGC D3D11 texture",
            &error,
        )
    })?;
    let mut descriptor = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `descriptor` is valid writable storage, and `texture` remains
    // alive for the call.
    unsafe { texture.GetDesc(&raw mut descriptor) };

    if descriptor.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
        return Err(invalid_frame("WGC returned a non-BGRA texture"));
    }
    if content_size.width() > descriptor.Width || content_size.height() > descriptor.Height {
        return Err(invalid_frame(
            "WGC content size exceeds the backing texture dimensions",
        ));
    }
    if descriptor.SampleDesc.Count != 1 {
        return Err(invalid_frame(
            "multisampled WGC textures cannot be copied to a staging texture",
        ));
    }

    let staging = create_staging_texture(d3d, descriptor)?;

    // SAFETY: source and destination descriptors are identical for dimensions,
    // format, mip levels, and array size; both resources remain live.
    unsafe { context.CopyResource(&staging, &texture) };

    let bytes = read_mapped_bgra(context, &staging, content_size)?;
    let row_stride = content_size
        .width()
        .checked_mul(4)
        .ok_or_else(|| invalid_frame("packed BGRA row stride exceeds u32"))?;
    Ok(CapturedImage::bgra8(content_size, row_stride, bytes))
}

fn create_staging_texture(
    d3d: &ID3D11Device,
    mut descriptor: D3D11_TEXTURE2D_DESC,
) -> Result<ID3D11Texture2D, StillCaptureError> {
    descriptor.Usage = D3D11_USAGE_STAGING;
    descriptor.BindFlags = 0;
    descriptor.CPUAccessFlags = u32::try_from(D3D11_CPU_ACCESS_READ.0)
        .map_err(|_| invalid_frame("invalid D3D11 CPU access flag"))?;
    descriptor.MiscFlags = 0;
    let mut staging = None;
    // SAFETY: the descriptor is copied from the live source texture and only
    // changed to the documented CPU-readable staging configuration. The output
    // pointer refers to initialized `Option` storage.
    unsafe { d3d.CreateTexture2D(&raw const descriptor, None, Some(&raw mut staging)) }.map_err(
        |error| {
            windows_error(
                StillCaptureErrorKind::DeviceLost,
                "create D3D11 staging texture",
                &error,
            )
        },
    )?;
    staging.ok_or_else(|| {
        StillCaptureError::new(
            StillCaptureErrorKind::DeviceLost,
            "create D3D11 staging texture",
            "D3D11 returned a null texture",
        )
    })
}

fn read_mapped_bgra(
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    content_size: PixelSize,
) -> Result<Vec<u8>, StillCaptureError> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: `mapped` is writable output storage and `staging` was created as
    // a CPU-readable staging texture. Subresource zero is its only mip/array
    // subresource for WGC's frame texture.
    unsafe { context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }.map_err(
        |error| {
            windows_error(
                StillCaptureErrorKind::DeviceLost,
                "map D3D11 staging texture",
                &error,
            )
        },
    )?;
    let _mapping = MapGuard {
        context,
        texture: staging,
    };

    let layout = validate_bgra_layout(content_size, mapped.RowPitch)?;
    if mapped.pData.is_null() {
        return Err(invalid_frame("D3D11 mapped the staging texture to null"));
    }

    let source_pitch = usize::try_from(mapped.RowPitch)
        .map_err(|_| invalid_frame("mapped row pitch does not fit address space"))?;
    let height = usize::try_from(content_size.height())
        .map_err(|_| invalid_frame("frame height does not fit address space"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(layout.total_bytes)
        .map_err(|error| {
            StillCaptureError::new(
                StillCaptureErrorKind::PlatformFailure,
                "allocate captured image",
                error.to_string(),
            )
        })?;
    bytes.resize(layout.total_bytes, 0);
    for row in 0..height {
        let source_offset = row
            .checked_mul(source_pitch)
            .ok_or_else(|| invalid_frame("mapped row offset overflows address space"))?;
        let destination_offset = row
            .checked_mul(layout.row_bytes)
            .ok_or_else(|| invalid_frame("destination row offset overflows address space"))?;
        // SAFETY: validation established `height * source_pitch` is addressable,
        // each row has at least `row_bytes`, mapped memory remains live until
        // `_mapping` drops, and the source is read-only/non-overlapping with Vec.
        let source = unsafe {
            std::slice::from_raw_parts(
                mapped.pData.cast::<u8>().add(source_offset),
                layout.row_bytes,
            )
        };
        let destination = &mut bytes[destination_offset..destination_offset + layout.row_bytes];
        destination.copy_from_slice(source);
    }

    Ok(bytes)
}

struct MapGuard<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}

impl Drop for MapGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: this guard is created only after a successful Map of exactly
        // this resource/subresource and cannot outlive either interface.
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

fn checked_size(size: windows::Graphics::SizeInt32) -> Result<PixelSize, StillCaptureError> {
    let width = u32::try_from(size.Width)
        .map_err(|_| invalid_frame("frame width is negative or out of range"))?;
    let height = u32::try_from(size.Height)
        .map_err(|_| invalid_frame("frame height is negative or out of range"))?;
    PixelSize::new(width, height).ok_or_else(|| invalid_frame("frame dimensions are empty"))
}

fn invalid_frame(message: impl Into<String>) -> StillCaptureError {
    StillCaptureError::new(
        StillCaptureErrorKind::InvalidFrame,
        "validate captured frame",
        message,
    )
}

fn target_not_found(message: impl Into<String>) -> StillCaptureError {
    StillCaptureError::new(
        StillCaptureErrorKind::TargetNotFound,
        "validate capture target",
        message,
    )
}

fn windows_error(
    default_kind: StillCaptureErrorKind,
    operation: &'static str,
    error: &WindowsError,
) -> StillCaptureError {
    coded_error(default_kind, operation, error.code().0, error.to_string())
}

fn coded_error(
    default_kind: StillCaptureErrorKind,
    operation: &'static str,
    code: i32,
    message: impl Into<String>,
) -> StillCaptureError {
    let kind = match code {
        E_ACCESS_DENIED => StillCaptureErrorKind::PermissionDenied,
        E_NO_INTERFACE | E_NOT_IMPLEMENTED | REGDB_E_CLASS_NOT_REGISTERED => {
            StillCaptureErrorKind::Unsupported
        }
        RO_E_CLOSED => StillCaptureErrorKind::TargetClosed,
        DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_HUNG | DXGI_ERROR_DEVICE_RESET => {
            StillCaptureErrorKind::DeviceLost
        }
        _ => default_kind,
    };
    StillCaptureError::new(
        kind,
        operation,
        format!("{} (HRESULT {code:#010x})", message.into()),
    )
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;

    use super::{physical_rect, wide_string};

    #[test]
    fn monitor_bounds_conversion_rejects_empty_or_inverted_rectangles() {
        assert!(physical_rect(RECT::default()).is_none());
        assert!(
            physical_rect(RECT {
                left: 10,
                top: 20,
                right: 5,
                bottom: 40,
            })
            .is_none()
        );
    }

    #[test]
    fn monitor_bounds_conversion_preserves_negative_virtual_origins() {
        let bounds = physical_rect(RECT {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 980,
        })
        .expect("valid monitor rectangle");
        assert_eq!(bounds.x(), -1920);
        assert_eq!(bounds.y(), -100);
        assert_eq!(bounds.size().width(), 1920);
        assert_eq!(bounds.size().height(), 1080);
    }

    #[test]
    fn monitor_device_name_stops_at_the_first_nul() {
        assert_eq!(wide_string(&[92, 92, 46, 92, 68, 0, 88]), r"\\.\D");
    }
}
