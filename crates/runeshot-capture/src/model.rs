use std::num::NonZeroU16;
use std::time::Duration;

/// An opaque display identity issued by a platform inventory.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DisplayId(u64);

impl DisplayId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// An opaque window identity issued by a platform inventory.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WindowId(u64);

impl WindowId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A non-empty size in physical pixels.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PixelSize {
    width: u32,
    height: u32,
}

impl PixelSize {
    pub const fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            None
        } else {
            Some(Self { width, height })
        }
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn height(self) -> u32 {
        self.height
    }
}

/// A rectangle in virtual-desktop physical-pixel coordinates.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PhysicalRect {
    x: i32,
    y: i32,
    size: PixelSize,
}

impl PhysicalRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
        match PixelSize::new(width, height) {
            Some(size) => Some(Self { x, y, size }),
            None => None,
        }
    }

    pub const fn x(self) -> i32 {
        self.x
    }

    pub const fn y(self) -> i32 {
        self.y
    }

    pub const fn size(self) -> PixelSize {
        self.size
    }
}

/// What the backend should capture.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CaptureTarget {
    Display(DisplayId),
    Window(WindowId),
    /// A region in virtual-desktop physical-pixel coordinates. A backend may
    /// compose more than one display when the rectangle crosses a boundary.
    Region(PhysicalRect),
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CaptureIntent {
    Still,
    #[default]
    Stream,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CursorCapture {
    Hidden,
    Visible,
    #[default]
    PlatformDefault,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PixelFormat {
    Bgra8Unorm,
    Rgba8Unorm,
    Rgba16Float,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PixelFormatPreference {
    #[default]
    Native,
    Exact(PixelFormat),
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FrameRateLimit {
    #[default]
    Source,
    FramesPerSecond(NonZeroU16),
}

/// A complete request accepted by a platform backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureRequest {
    pub target: CaptureTarget,
    pub intent: CaptureIntent,
    pub cursor: CursorCapture,
    pub pixel_format: PixelFormatPreference,
    pub frame_rate: FrameRateLimit,
}

impl CaptureRequest {
    pub fn new(target: CaptureTarget) -> Self {
        Self {
            target,
            intent: CaptureIntent::default(),
            cursor: CursorCapture::default(),
            pixel_format: PixelFormatPreference::default(),
            frame_rate: FrameRateLimit::default(),
        }
    }
}

/// A monotonic timestamp relative to the platform's boot/session clock.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FrameTimestamp(Duration);

impl FrameTimestamp {
    pub const fn new(value: Duration) -> Self {
        Self(value)
    }

    pub const fn get(self) -> Duration {
        self.0
    }
}

/// Frame metadata plus a backend-owned payload, such as a GPU texture lease.
#[derive(Debug)]
pub struct CaptureFrame<Payload> {
    pub sequence: u64,
    pub timestamp: FrameTimestamp,
    pub content_size: PixelSize,
    pub pixel_format: PixelFormat,
    pub payload: Payload,
}
