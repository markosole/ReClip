//! Verifies capture exclusion by reading back only pixels inside a window this test owns.

use ::windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use ::windows::Win32::Graphics::Dwm::DwmFlush;
use ::windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use ::windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT, UpdateWindow,
};
use ::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ::windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use ::windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use ::windows::core::{PCWSTR, w};
use runeshot_capture::{CaptureTarget, PhysicalRect};

use super::tests::TestWindow;
use super::*;
use crate::{DisplayColorMode, WindowsInventoryProvider, WindowsRecordingOutline};

const FIXTURE_CLASS: PCWSTR = w!("RuneShot.OutlinePixelFixture");
const BLUE: COLORREF = COLORREF(0x00cb_5e20);

#[test]
#[ignore = "requires DWM and an interactive display; reads only the owned fixture rectangle"]
fn native_dotted_outline_is_excluded_from_actual_capture_pixels() {
    const SIZE: u32 = 64;
    let _dpi = FixtureDpi::new();
    let snapshot = WindowsInventoryProvider::new().snapshot().unwrap();
    let displays = &snapshot.inventory().displays;
    let display = displays
        .iter()
        .find(|display| display.color_mode != DisplayColorMode::Hdr)
        .or_else(|| displays.first())
        .expect("fixture needs an interactive monitor");
    let area = display.work_area.unwrap_or(display.bounds);
    let region = PhysicalRect::new(area.x() + 100, area.y() + 128, SIZE, SIZE).unwrap();
    let _window = create_fixture(region.x() - 8, region.y() - 8, SIZE + 16);
    let mut outline =
        WindowsRecordingOutline::show(&snapshot, &CaptureTarget::Region(region), region).unwrap();
    outline.refresh().unwrap();
    // SAFETY: Flush synchronizes DWM with the owned solid-fill fixture and outline before WGC.
    unsafe { DwmFlush() }.unwrap();
    let _apartment = RoApartment::initialize().unwrap();
    let devices =
        create_d3d_device_with_flags(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT)
            .unwrap();
    let target =
        NativeCaptureTarget::resolve(&snapshot, &CaptureTarget::Display(display.id)).unwrap();
    let crop = Crop::on_display(region, display.bounds).unwrap();
    let stream = Stream::prepare(target, Some(crop), &devices, false).unwrap();
    let staging = staging_texture(&devices, SIZE);
    stream.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if stream.copy_latest(&devices.context, &staging).unwrap() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "WGC should produce a fixture frame"
        );
        std::thread::sleep(Duration::from_millis(4));
    }
    assert_fixture_pixels(&devices, &staging, SIZE as usize);
}

fn create_fixture(x: i32, y: i32, size: u32) -> TestWindow {
    let size = i32::try_from(size).unwrap();
    // SAFETY: test-private class and window are owned by this thread. The callback receives only
    // the HWND and standard paint messages. The fixture cannot steal input focus.
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(fixture_proc),
            hInstance: instance,
            lpszClassName: FIXTURE_CLASS,
            ..WNDCLASSW::default()
        };
        assert_ne!(RegisterClassW(&raw const class), 0);
        let window = TestWindow(
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                FIXTURE_CLASS,
                w!("RuneShot outline pixel fixture"),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                size,
                size,
                None,
                None,
                Some(instance),
                None,
            )
            .unwrap(),
        );
        let _ = UpdateWindow(window.0);
        window
    }
}

unsafe extern "system" fn fixture_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: on WM_PAINT the OS owns the paint context, and all GDI resources and initialized
    // storage live through these synchronous calls and are released before returning.
    unsafe {
        if message == WM_PAINT {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(window, &raw mut paint);
            let brush = CreateSolidBrush(BLUE);
            FillRect(dc, &raw const paint.rcPaint, brush);
            let _ = DeleteObject(brush.into());
            let _ = EndPaint(window, &raw const paint);
            LRESULT(0)
        } else {
            DefWindowProcW(window, message, wparam, lparam)
        }
    }
}

fn staging_texture(devices: &DeviceBundle, size: u32) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size,
        Height: size,
        ArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
        ..D3D11_TEXTURE2D_DESC::default()
    };
    let mut staging = None;
    // SAFETY: the initialized descriptor and writable output produce a 64×64 staging texture.
    unsafe {
        devices
            .d3d
            .CreateTexture2D(&raw const desc, None, Some(&raw mut staging))
    }
    .unwrap();
    staging.unwrap()
}

fn assert_fixture_pixels(devices: &DeviceBundle, staging: &ID3D11Texture2D, size: usize) {
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: Map borrows the CPU-readable texture until Unmap. The loop reads only its own
    // 64×64 test pixels, and errors are asserted after release. No captured pixels leave memory.
    let (center, mismatch) = unsafe {
        devices
            .context
            .Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut map))
            .unwrap();
        let row = |y| {
            std::slice::from_raw_parts(
                map.pData
                    .cast::<[u8; 4]>()
                    .byte_add(y * map.RowPitch as usize),
                size,
            )
        };
        // Compare with the blue fixture's center, which is unaffected by the outline and
        // experiences the same monitor color transform as the perimeter pixels.
        let center = row(size / 2)[size / 2];
        let mismatch = (0..size).find_map(|y| {
            row(y)
                .iter()
                .position(|pixel| {
                    pixel[..3]
                        .iter()
                        .zip(center)
                        .any(|(channel, reference)| channel.abs_diff(reference) > 2)
                })
                .map(|x| (x, y))
        });
        devices.context.Unmap(staging, 0);
        (center, mismatch)
    };
    assert!(
        center[0] > center[1].saturating_add(20) && center[0] > center[2].saturating_add(40),
        "capture contains the owned blue fixture, got {center:?}"
    );
    assert_eq!(
        mismatch, None,
        "recording overlay must leave every fixture pixel intact"
    );
}

struct FixtureDpi(DPI_AWARENESS_CONTEXT);

impl FixtureDpi {
    fn new() -> Self {
        // SAFETY: change only this test thread to physical coordinates for our fixture window.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for FixtureDpi {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: restore the context returned for this test thread.
            let _ = unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}
