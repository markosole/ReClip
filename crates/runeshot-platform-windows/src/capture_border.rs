//! Shared Windows Graphics Capture border consent for packaged builds.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Graphics::Capture::{
    GraphicsCaptureAccess, GraphicsCaptureAccessKind, GraphicsCaptureSession,
};
use windows::Security::Authorization::AppCapabilityAccess::{
    AppCapability, AppCapabilityAccessStatus,
};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::core::HSTRING;

use crate::still_capture::native::RoApartment;

static BORDERLESS_GRANT: AtomicBool = AtomicBool::new(false);

pub(crate) fn request_borderless_capture() {
    static REQUEST_PENDING: AtomicBool = AtomicBool::new(false);
    let mut name_length = 0;
    // SAFETY: a null name and valid length pointer query for a package identity. Only packaged
    // builds can declare graphicsCaptureWithoutBorder and request the user's borderless consent.
    if unsafe { GetCurrentPackageFullName(&raw mut name_length, None) } != ERROR_INSUFFICIENT_BUFFER
    {
        return;
    }
    let access = AppCapability::Create(&HSTRING::from("graphicsCaptureWithoutBorder"))
        .and_then(|capability| capability.CheckAccess());
    if let Ok(status) = access {
        BORDERLESS_GRANT.store(
            status == AppCapabilityAccessStatus::Allowed,
            Ordering::Release,
        );
        if status != AppCapabilityAccessStatus::UserPromptRequired {
            return;
        }
    }
    if REQUEST_PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    // The OS consent UI may stay open indefinitely. Its worker never owns capture resources.
    let consent = std::thread::Builder::new()
        .name("runeshot-borderless-consent".to_owned())
        .spawn(|| {
            if let Ok(_apartment) = RoApartment::initialize() {
                let access = GraphicsCaptureAccess::RequestAccessAsync(
                    GraphicsCaptureAccessKind::Borderless,
                )
                .and_then(|request| request.join());
                if let Ok(status) = access {
                    BORDERLESS_GRANT.store(
                        status == AppCapabilityAccessStatus::Allowed,
                        Ordering::Release,
                    );
                }
            }
            REQUEST_PENDING.store(false, Ordering::Release);
        });
    if consent.is_err() {
        REQUEST_PENDING.store(false, Ordering::Release);
    }
}

pub(crate) fn apply_borderless_capture(session: &GraphicsCaptureSession) -> bool {
    let allowed = BORDERLESS_GRANT.load(Ordering::Acquire);
    if allowed {
        let _ = session.SetIsBorderRequired(false);
    }
    allowed
}
