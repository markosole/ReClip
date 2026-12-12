//! D3D11 BGRA-to-NV12 conversion and a Media Foundation MP4 writer. MF returns each of the
//! three GPU samples to its allocator only after the pipeline releases it.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::time::Instant;

use ::windows::Win32::Foundation::E_POINTER;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEX2D_ARRAY_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2DARRAY, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use ::windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use ::windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFByteStream, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType,
    IMFSample, IMFSinkWriter, IMFSinkWriterEx, IMFVideoSampleAllocatorEx,
    MF_E_SAMPLEALLOCATOR_EMPTY, MF_LOW_LATENCY, MF_MT_AAC_PAYLOAD_TYPE,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SA_D3D11_AWARE, MF_SA_D3D11_BINDFLAGS, MF_SA_D3D11_USAGE, MF_SINK_WRITER_D3D_MANAGER,
    MF_TRANSCODE_CONTAINERTYPE, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFCreateVideoSampleAllocatorEx, MFMediaType_Audio,
    MFMediaType_Video, MFNominalRange_16_235, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_HARDWARE_URL_Attribute, MFTranscodeContainerType_MPEG4, MFVideoFormat_H264,
    MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, eAVEncH264VProfile_Main,
    eAVEncH265VProfile_Main_420_8,
};
use ::windows::core::{Error, GUID, Interface, PCWSTR};

use super::audio::{CHANNELS, SAMPLE_RATE};
use super::{
    Crop, WindowsRecordingConfig, WindowsRecordingError, trace_stage, wide_path, windows_result,
};
use crate::recording::{RecordingCodec, RecordingEncoder, RecordingQuality};

const SAMPLE_LIMIT: u32 = 3;

pub(super) struct Encoder {
    writer: IMFSinkWriter,
    allocator: IMFVideoSampleAllocatorEx,
    stream: u32,
    audio_stream: Option<u32>,
    processor: Processor,
    software: Option<SoftwareReadback>,
}

impl Encoder {
    pub(super) fn open(
        path: &Path,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        crop: Crop,
        config: &WindowsRecordingConfig,
        audio: bool,
    ) -> Result<Self, WindowsRecordingError> {
        let wide = wide_path(path)?;
        let started = Instant::now();
        let trace = std::env::var_os("RUNESHOT_RECORDING_TRACE_RESOURCES")
            .is_some_and(|value| value == "1");
        let processor = Processor::new(device, context, crop, config.fps.value())?;
        trace_stage(trace, started, "encoder video processor ready");
        let software = if config.encoder == RecordingEncoder::Software {
            Some(windows_result(
                "prepare bounded software encoding buffers",
                SoftwareReadback::new(device, context, crop, config.fps.value()),
            )?)
        } else {
            None
        };
        Self::init(&wide, device, processor, software, crop, config, audio)
    }

    fn init(
        wide: &[u16],
        device: &ID3D11Device,
        processor: Processor,
        software: Option<SoftwareReadback>,
        crop: Crop,
        config: &WindowsRecordingConfig,
        audio: bool,
    ) -> Result<Self, WindowsRecordingError> {
        // SAFETY: Media Foundation is initialized and the callers own all input interfaces. The
        // allocator and writer retain COM references to the manager after the setup variables drop.
        unsafe {
            let mut token = 0;
            let mut manager = None;
            windows_result(
                "create MF DXGI manager",
                MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager),
            )?;
            let manager = windows_result("obtain MF DXGI manager", required(manager))?;
            windows_result(
                "associate D3D11 device with MF",
                manager.ResetDevice(device, token),
            )?;

            let fps = config.fps.value();
            let input = windows_result(
                "configure NV12 input media type",
                video_type(&MFVideoFormat_NV12, crop, fps),
            )?;
            let attrs = windows_result("allocate MP4 writer attributes", attributes(4))?;
            windows_result(
                "set MP4 container",
                attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4),
            )?;
            windows_result(
                "select encoder acceleration",
                attrs.SetUINT32(
                    &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                    u32::from(software.is_none()),
                ),
            )?;
            windows_result(
                "set low-latency encoding",
                attrs.SetUINT32(&MF_LOW_LATENCY, 1),
            )?;
            if software.is_none() {
                windows_result(
                    "associate DXGI manager with MP4 writer",
                    attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager),
                )?;
            }
            let writer = windows_result(
                "open MP4 writer",
                MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None::<&IMFByteStream>, &attrs),
            )?;
            let stream = add_video_track(&writer, &input, crop, config)?;
            let audio_stream = audio
                .then(|| windows_result("configure AAC track", add_audio_track(&writer)))
                .transpose()?;

            let allocator = windows_result(
                "allocate three NV12 video samples",
                allocator(
                    Some(&manager),
                    &input,
                    if software.is_some() { 1 } else { SAMPLE_LIMIT },
                ),
            )?;
            windows_result("begin MP4 writing", writer.BeginWriting())?;
            Ok(Self {
                writer,
                allocator,
                stream,
                audio_stream,
                processor,
                software,
            })
        }
    }

    pub(super) fn source_texture(&self) -> &ID3D11Texture2D {
        &self.processor.source
    }

    /// Returns `false` on backpressure. The caller drops that tick rather than queuing raw frames.
    pub(super) fn write(
        &mut self,
        time: i64,
        duration: i64,
    ) -> Result<bool, WindowsRecordingError> {
        // SAFETY: the allocator and writer are used on their MTA thread; the owned sample is
        // populated before transfer and recycled only when the writer releases its reference.
        unsafe {
            let cpu_sample = if let Some(software) = &self.software {
                let Some(sample) = allocate(&software.allocator)? else {
                    return Ok(false);
                };
                Some(sample)
            } else {
                None
            };
            let Some(sample) = allocate(&self.allocator)? else {
                return Ok(false);
            };
            self.processor.convert(&sample)?;
            let sample = if let (Some(software), Some(cpu_sample)) = (&self.software, cpu_sample) {
                windows_result(
                    "read NV12 video for software encoding",
                    software.copy(&sample, &cpu_sample),
                )?;
                cpu_sample
            } else {
                sample
            };
            windows_result("set video timestamp", sample.SetSampleTime(time))?;
            windows_result("set video duration", sample.SetSampleDuration(duration))?;
            windows_result(
                "encode video sample",
                self.writer.WriteSample(self.stream, &sample),
            )?;
        }
        Ok(true)
    }

    pub(super) const fn has_audio(&self) -> bool {
        self.audio_stream.is_some()
    }

    pub(super) fn mark_audio_gap(&self, time: i64) -> Result<(), WindowsRecordingError> {
        if let Some(stream) = self.audio_stream {
            // SAFETY: the writer accepts a stream tick on this configured audio stream.
            windows_result("mark dropped recording audio", unsafe {
                self.writer.SendStreamTick(stream, time)
            })?;
        }
        Ok(())
    }

    pub(super) fn write_audio(
        &self,
        time: i64,
        duration: i64,
        pcm: &[[i16; CHANNELS as usize]],
    ) -> Result<(), WindowsRecordingError> {
        let Some(stream) = self.audio_stream else {
            return Ok(());
        };
        // SAFETY: the begun writer owns the audio stream. `pcm` is tightly packed by Rust's
        // array layout and copied into an owned MF buffer before the sink borrows the sample.
        windows_result(
            "encode AAC audio sample",
            (|| unsafe {
                let bytes = std::mem::size_of_val(pcm);
                let length = u32::try_from(bytes).expect("audio writer blocks are bounded");
                let buffer = MFCreateMemoryBuffer(length)?;
                let mut data = std::ptr::null_mut();
                buffer.Lock(&raw mut data, None, None)?;
                std::ptr::copy_nonoverlapping(pcm.as_ptr().cast::<u8>(), data, bytes);
                buffer.Unlock()?;
                buffer.SetCurrentLength(length)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(time)?;
                sample.SetSampleDuration(duration)?;
                self.writer.WriteSample(stream, &sample)
            })(),
        )
    }

    pub(super) fn finalize(self) -> Result<(), WindowsRecordingError> {
        // SAFETY: this worker owns the begun writer; no further samples may be submitted.
        windows_result("finalize MP4", unsafe { self.writer.Finalize() })
    }
}

fn allocate(
    allocator: &IMFVideoSampleAllocatorEx,
) -> Result<Option<IMFSample>, WindowsRecordingError> {
    // SAFETY: the allocator belongs to this MTA worker and owns its complete pool.
    match unsafe { allocator.AllocateSample() } {
        Ok(sample) => Ok(Some(sample)),
        Err(error) if error.code() == MF_E_SAMPLEALLOCATOR_EMPTY => Ok(None),
        Err(error) => Err(WindowsRecordingError::new(
            "allocate video sample",
            error.to_string(),
        )),
    }
}

fn target_bitrate(crop: Crop, fps: u32, quality: RecordingQuality) -> u32 {
    let divisor = match quality {
        RecordingQuality::Compact => 16,
        RecordingQuality::Balanced => 8,
        RecordingQuality::High => 5,
    };
    let bitrate = u64::from(crop.width) * u64::from(crop.height) * u64::from(fps) / divisor;
    u32::try_from(bitrate.clamp(600_000, 48_000_000)).expect("clamped bitrate fits u32")
}

fn add_video_track(
    writer: &IMFSinkWriter,
    input: &IMFMediaType,
    crop: Crop,
    config: &WindowsRecordingConfig,
) -> Result<u32, WindowsRecordingError> {
    let fps = config.fps.value();
    let (codec, profile) = match config.codec {
        RecordingCodec::H264 => (MFVideoFormat_H264, eAVEncH264VProfile_Main.0),
        RecordingCodec::Hevc => (MFVideoFormat_HEVC, eAVEncH265VProfile_Main_420_8.0),
    };
    let output = windows_result(
        "configure recording output media type",
        video_type(&codec, crop, fps),
    )?;
    // SAFETY: the writer and media types belong to this initialized MTA. The writer retains
    // references as needed after the types leave this scope.
    let stream = unsafe {
        windows_result(
            "set recording bitrate",
            output.SetUINT32(
                &MF_MT_AVG_BITRATE,
                target_bitrate(crop, fps, config.quality),
            ),
        )?;
        windows_result(
            "set recording codec profile",
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.cast_unsigned()),
        )?;
        let stream = windows_result("add video track", writer.AddStream(&output))?;
        writer
            .SetInputMediaType(stream, input, None::<&IMFAttributes>)
            .map_err(|error| {
                WindowsRecordingError::new(
                    "select recording encoder",
                    format!(
                        "{:?} with {:?} encoding is unavailable at {}×{} {fps} fps. {error}",
                        config.codec, config.encoder, crop.width, crop.height
                    ),
                )
            })?;
        stream
    };
    verify_acceleration(writer, stream, config.codec, config.encoder)?;
    Ok(stream)
}

fn verify_acceleration(
    writer: &IMFSinkWriter,
    stream: u32,
    codec: RecordingCodec,
    encoding: RecordingEncoder,
) -> Result<(), WindowsRecordingError> {
    // SAFETY: SetInputMediaType has negotiated the live video transform chain. Query its
    // encoder specifically, leaving any independently configured audio encoder unrestricted.
    let check: ::windows::core::Result<bool> = (|| unsafe {
        let writer = writer.cast::<IMFSinkWriterEx>()?;
        for index in 0..4 {
            let mut category = GUID::zeroed();
            let mut transform = None;
            writer.GetTransformForStream(
                stream,
                index,
                Some(&raw mut category),
                &raw mut transform,
            )?;
            if category == MFT_CATEGORY_VIDEO_ENCODER {
                let attrs = required(transform)?.GetAttributes().ok();
                let hardware = attrs.as_ref().is_some_and(|attrs| {
                    attrs
                        .GetStringLength(&MFT_ENUM_HARDWARE_URL_Attribute)
                        .is_ok()
                });
                let d3d = attrs.is_some_and(|attrs| {
                    attrs
                        .GetUINT32(&MF_SA_D3D11_AWARE)
                        .is_ok_and(|value| value != 0)
                });
                return Ok(match encoding {
                    RecordingEncoder::Hardware => hardware && d3d,
                    RecordingEncoder::Software => !hardware,
                });
            }
        }
        Ok(false)
    })();
    match check {
        Ok(true) => Ok(()),
        Ok(false) | Err(_) => Err(WindowsRecordingError::new(
            "validate recording encoder",
            format!(
                "{codec:?} with {encoding:?} encoding is unavailable for this target. Choose another encoder in Settings."
            ),
        )),
    }
}

fn add_audio_track(writer: &IMFSinkWriter) -> ::windows::core::Result<u32> {
    // SAFETY: the initialized sink writer owns the stream. Media Foundation copies the supplied
    // PCM and AAC type attributes. Both sides have the same channel count and sample frequency.
    unsafe {
        let output = MFCreateMediaType()?;
        let input = MFCreateMediaType()?;
        for media in [&output, &input] {
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
            media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(CHANNELS))?;
            media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        }
        output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)?;
        output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, u32::from(CHANNELS) * 2)?;
        input.SetUINT32(
            &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
            SAMPLE_RATE * u32::from(CHANNELS) * 2,
        )?;
        let stream = writer.AddStream(&output)?;
        writer.SetInputMediaType(stream, &input, None::<&IMFAttributes>)?;
        Ok(stream)
    }
}

fn attributes(capacity: u32) -> ::windows::core::Result<IMFAttributes> {
    let mut attrs = None;
    // SAFETY: MF is initialized and `attrs` is an initialized, writable interface out-pointer.
    unsafe { MFCreateAttributes(&raw mut attrs, capacity) }?;
    required(attrs)
}

fn video_type(kind: &GUID, crop: Crop, fps: u32) -> ::windows::core::Result<IMFMediaType> {
    let size = (u64::from(crop.width) << 32) | u64::from(crop.height);
    // SAFETY: MF is initialized and the GUID pointers name local or static attribute keys.
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media.SetGUID(&MF_MT_SUBTYPE, kind)?;
        media.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        media.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        media.SetUINT32(
            &MF_MT_INTERLACE_MODE,
            MFVideoInterlace_Progressive.0.cast_unsigned(),
        )?;
        media.SetUINT32(
            &MF_MT_VIDEO_NOMINAL_RANGE,
            MFNominalRange_16_235.0.cast_unsigned(),
        )?;
        media.SetUINT32(
            &MF_MT_YUV_MATRIX,
            MFVideoTransferMatrix_BT709.0.cast_unsigned(),
        )?;
        media.SetUINT32(
            &MF_MT_VIDEO_PRIMARIES,
            MFVideoPrimaries_BT709.0.cast_unsigned(),
        )?;
        media.SetUINT32(
            &MF_MT_TRANSFER_FUNCTION,
            MFVideoTransFunc_709.0.cast_unsigned(),
        )?;
        Ok(media)
    }
}

fn allocator(
    manager: Option<&IMFDXGIDeviceManager>,
    input: &IMFMediaType,
    samples: u32,
) -> ::windows::core::Result<IMFVideoSampleAllocatorEx> {
    let attrs = attributes(2)?;
    // SAFETY: the IID and `Interface::from_raw` type match. A successful call transfers the owned
    // COM reference into `allocator`. The DXGI manager belongs to the same device as the writer.
    unsafe {
        let mut raw = std::ptr::null_mut::<c_void>();
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &raw mut raw)?;
        let allocator = interface::<IMFVideoSampleAllocatorEx>(raw)?;
        if let Some(manager) = manager {
            allocator.SetDirectXManager(manager)?;
            attrs.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0.cast_unsigned())?;
            attrs.SetUINT32(
                &MF_SA_D3D11_BINDFLAGS,
                D3D11_BIND_RENDER_TARGET.0.cast_unsigned(),
            )?;
        }
        allocator.InitializeSampleAllocatorEx(samples, samples, &attrs, input)?;
        Ok(allocator)
    }
}

struct SoftwareReadback {
    allocator: IMFVideoSampleAllocatorEx,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    width: usize,
    rows: usize,
}

impl SoftwareReadback {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        crop: Crop,
        fps: u32,
    ) -> ::windows::core::Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: crop.width,
            Height: crop.height,
            ArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
            ..D3D11_TEXTURE2D_DESC::default()
        };
        let mut staging = None;
        // SAFETY: the descriptor is initialized and the COM pointer slot is writable.
        unsafe { device.CreateTexture2D(&raw const desc, None, Some(&raw mut staging)) }?;
        let input = video_type(&MFVideoFormat_NV12, crop, fps)?;
        Ok(Self {
            allocator: allocator(None, &input, SAMPLE_LIMIT)?,
            context: context.clone(),
            staging: required(staging)?,
            width: crop.width as usize,
            rows: (crop.height + crop.height / 2) as usize,
        })
    }

    fn copy(&self, gpu_sample: &IMFSample, cpu_sample: &IMFSample) -> ::windows::core::Result<()> {
        // SAFETY: the staging texture has one subresource and matches the allocator's NV12
        // planes. CPU access remains scoped to Map/Unmap, even when the copy fails.
        unsafe {
            let source = gpu_sample.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>()?;
            let mut raw = std::ptr::null_mut();
            source.GetResource(&ID3D11Texture2D::IID, &raw mut raw)?;
            let texture = interface::<ID3D11Texture2D>(raw)?;
            self.context.CopySubresourceRegion(
                &self.staging,
                0,
                0,
                0,
                0,
                &texture,
                source.GetSubresourceIndex()?,
                None,
            );
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
            let copy = self.copy_rows(&mapped, cpu_sample);
            self.context.Unmap(&self.staging, 0);
            copy
        }
    }

    fn copy_rows(
        &self,
        mapped: &D3D11_MAPPED_SUBRESOURCE,
        sample: &IMFSample,
    ) -> ::windows::core::Result<()> {
        let source_pitch = mapped.RowPitch as usize;
        let length = u32::try_from(self.width * self.rows).expect("validated NV12 dimensions");
        if source_pitch < self.width || mapped.pData.is_null() {
            return Err(Error::from_hresult(E_POINTER));
        }
        // SAFETY: the source is mapped for the full NV12 texture. `Lock` yields a contiguous
        // view and reports its capacity, including for pitched Media Foundation 2D buffers.
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            let mut output = std::ptr::null_mut();
            let mut capacity = 0;
            buffer.Lock(&raw mut output, Some(&raw mut capacity), None)?;
            if output.is_null() || capacity < length {
                buffer.Unlock()?;
                return Err(Error::from_hresult(E_POINTER));
            }
            let source = mapped.pData.cast::<u8>();
            for row in 0..self.rows {
                std::ptr::copy_nonoverlapping(
                    source.add(row * source_pitch),
                    output.add(row * self.width),
                    self.width,
                );
            }
            buffer.Unlock()?;
            buffer.SetCurrentLength(length)
        }
    }
}

struct TargetView {
    texture: ID3D11Texture2D,
    subresource: u32,
    view: ID3D11VideoProcessorOutputView,
}

struct Processor {
    source: ID3D11Texture2D,
    input: ID3D11VideoProcessorInputView,
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    blitter: ID3D11VideoProcessor,
    views: Vec<TargetView>,
}

impl Processor {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        crop: Crop,
        fps: u32,
    ) -> Result<Self, WindowsRecordingError> {
        windows_result(
            "initialize D3D11 video processor",
            Self::create(device, context, crop, fps),
        )
    }

    fn create(
        d3d: &ID3D11Device,
        immediate: &ID3D11DeviceContext,
        crop: Crop,
        fps: u32,
    ) -> ::windows::core::Result<Self> {
        let device = d3d.cast::<ID3D11VideoDevice>()?;
        let context = immediate.cast::<ID3D11VideoContext1>()?;
        let rate = DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        };
        let frame_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: crop.width,
            InputHeight: crop.height,
            OutputFrameRate: rate,
            OutputWidth: crop.width,
            OutputHeight: crop.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: crop.width,
            Height: crop.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            ..D3D11_TEXTURE2D_DESC::default()
        };
        let view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC::default()
        };
        // SAFETY: all descriptors are owned valid storage. Returned interfaces are owned, and
        // the source stays alive with the view. Explicit color spaces match the MF media types.
        unsafe {
            let enumerator = device.CreateVideoProcessorEnumerator(&raw const frame_desc)?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            let mut source = None;
            d3d.CreateTexture2D(&raw const texture_desc, None, Some(&raw mut source))?;
            let source = required(source)?;
            let mut input = None;
            device.CreateVideoProcessorInputView(
                &source,
                &enumerator,
                &raw const view_desc,
                Some(&raw mut input),
            )?;
            let input = required(input)?;
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            Ok(Self {
                source,
                input,
                device,
                context,
                enumerator,
                blitter: processor,
                views: Vec::with_capacity(SAMPLE_LIMIT as usize),
            })
        }
    }

    fn convert(&mut self, sample: &IMFSample) -> Result<(), WindowsRecordingError> {
        windows_result("convert GPU frame to NV12", self.blit(sample))
    }

    fn target_view(
        &mut self,
        buffer: &IMFDXGIBuffer,
    ) -> ::windows::core::Result<ID3D11VideoProcessorOutputView> {
        // SAFETY: the requested interface matches the owned pointer cast. DXGI returns a live
        // texture and a valid subresource index from the sample allocator.
        let (texture, subresource) = unsafe {
            let mut raw = std::ptr::null_mut::<c_void>();
            buffer.GetResource(&ID3D11Texture2D::IID, &raw mut raw)?;
            (
                interface::<ID3D11Texture2D>(raw)?,
                buffer.GetSubresourceIndex()?,
            )
        };
        if let Some(entry) = self
            .views
            .iter()
            .find(|entry| entry.texture == texture && entry.subresource == subresource)
        {
            return Ok(entry.view.clone());
        }
        if self.views.len() >= SAMPLE_LIMIT as usize {
            return Err(Error::from_hresult(MF_E_SAMPLEALLOCATOR_EMPTY));
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: desc is initialized writable memory. The allocator requested one mip level.
        unsafe { texture.GetDesc(&raw mut desc) };
        let mut view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC::default()
        };
        if desc.ArraySize > 1 {
            view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_VPOV {
                        MipSlice: 0,
                        FirstArraySlice: subresource,
                        ArraySize: 1,
                    },
                },
            };
        }
        let mut view = None;
        // SAFETY: the allocator created the GPU texture with render-target binding. The view
        // stays alive in `views` and selects exactly the sample's slice.
        unsafe {
            self.device.CreateVideoProcessorOutputView(
                &texture,
                &self.enumerator,
                &raw const view_desc,
                Some(&raw mut view),
            )
        }?;
        let view = required(view)?;
        self.views.push(TargetView {
            texture,
            subresource,
            view: view.clone(),
        });
        Ok(view)
    }

    fn blit(&mut self, sample: &IMFSample) -> ::windows::core::Result<()> {
        // SAFETY: the allocator produces a single owned NV12 buffer. VideoProcessorBlt borrows the
        // stream only during the call; we explicitly release the temporary cloned input afterwards.
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            let surface = buffer.cast::<IMFDXGIBuffer>()?;
            let target = self.target_view(&surface)?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input.clone())),
                ..D3D11_VIDEO_PROCESSOR_STREAM::default()
            };
            let blit = self.context.VideoProcessorBlt(
                &self.blitter,
                &target,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            blit?;
            let packed_len = buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
            buffer.SetCurrentLength(packed_len)
        }
    }
}

fn required<T>(out: Option<T>) -> ::windows::core::Result<T> {
    out.ok_or_else(|| Error::from_hresult(E_POINTER))
}

/// SAFETY: `raw` must be null or an owned COM pointer for `T::IID`.
unsafe fn interface<T: Interface>(raw: *mut c_void) -> ::windows::core::Result<T> {
    if raw.is_null() {
        return Err(Error::from_hresult(E_POINTER));
    }
    // SAFETY: callers transfer an owned reference for this specific interface.
    Ok(unsafe { T::from_raw(raw) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_tracks_resolution_and_frame_rate_with_bounded_bitrates() {
        let crop = Crop {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let compact = target_bitrate(crop, 60, RecordingQuality::Compact);
        let balanced = target_bitrate(crop, 60, RecordingQuality::Balanced);
        let high = target_bitrate(crop, 60, RecordingQuality::High);
        assert!(compact < balanced && balanced < high);
        assert_eq!(
            target_bitrate(crop, 30, RecordingQuality::Balanced) * 2,
            balanced
        );
        let minimum = Crop {
            width: 16,
            height: 16,
            ..crop
        };
        let maximum = Crop {
            width: 4096,
            height: 2304,
            ..crop
        };
        assert_eq!(
            target_bitrate(minimum, 30, RecordingQuality::Compact),
            600_000
        );
        assert_eq!(
            target_bitrate(maximum, 60, RecordingQuality::High),
            48_000_000
        );
    }
}
