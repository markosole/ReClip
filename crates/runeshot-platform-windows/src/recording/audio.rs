//! WASAPI capture and a fixed-duration stereo mixer on the recording worker.

use std::slice;

use ::windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use ::windows::Win32::Foundation::E_INVALIDARG;
use ::windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_NOPERSIST, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE,
    IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, IMMEndpoint,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole, eMultimedia, eRender,
};
use ::windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantToStringAlloc,
};
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use ::windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use ::windows::core::{Error, HSTRING, Interface, PCWSTR, PWSTR};

use super::{AudioSource, Encoder, RecordingMicrophone, Shared, WindowsRecordingError};

pub(super) const SAMPLE_RATE: u32 = 48_000;
pub(super) const CHANNELS: u16 = 2;
const CHANNEL_COUNT: usize = CHANNELS as usize;
const TICKS_PER_SECOND: i64 = 10_000_000;
const PACKET_BUFFER_TICKS: i64 = 2_000_000;
const BLOCK_FRAMES: usize = 960; // 20 ms per writer sample.
const MIX_LATENCY_TICKS: i64 = 800_000;
pub(super) const RING_FRAMES: i64 = 9_600; // At most 200 ms of in-flight mixed audio.
const MAX_PACKETS_PER_TICK: usize = 32;
const DRIFT_TOLERANCE: i64 = SAMPLE_RATE as i64 / 200; // 5 ms, above ordinary packet jitter.

pub(super) fn recording_microphones() -> ::windows::core::Result<Vec<RecordingMicrophone>> {
    // SAFETY: the caller initialized COM. The endpoint collection and property store own their
    // COM references. Each returned string/variant is copied before its storage is released.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoints = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut microphones = Vec::new();
        for index in 0..endpoints.GetCount()? {
            let device = endpoints.Item(index)?;
            let id = take_device_string(device.GetId()?);
            let name = device.OpenPropertyStore(STGM_READ).and_then(|store| {
                let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
                let name = PropVariantToStringAlloc(&raw const value);
                let _ = PropVariantClear(&raw mut value);
                name.map(take_device_string)
            });
            microphones.push(RecordingMicrophone {
                id,
                name: name
                    .ok()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| format!("Microphone {}", index + 1)),
            });
        }
        microphones.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        Ok(microphones)
    }
}

fn take_device_string(value: PWSTR) -> String {
    // SAFETY: this helper takes ownership of a COM-allocated, NUL-terminated string.
    unsafe {
        let string = if value.is_null() {
            String::new()
        } else {
            String::from_utf16_lossy(value.as_wide())
        };
        CoTaskMemFree(Some(value.0.cast()));
        string
    }
}

pub(super) struct CaptureAudio {
    microphone: Option<Endpoint>,
    system: Option<Endpoint>,
    mixer: Mixer,
    segment: Option<Segment>,
    qpc_frequency: i64,
}

impl CaptureAudio {
    pub(super) fn open(shared: &Shared, microphone_device: Option<&str>) -> Self {
        let mut frequency = 0;
        // SAFETY: frequency is writable storage for the process-wide counter's frequency.
        let clock = unsafe { QueryPerformanceFrequency(&raw mut frequency) };
        // SAFETY: the recording worker initialized a COM MTA before probing default endpoints.
        let devices = if clock.is_ok() && frequency > 0 {
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()
        } else {
            None
        };
        let (microphone, system) = if let Some(devices) = &devices {
            (
                open_endpoint(devices, shared, AudioSource::Microphone, microphone_device),
                open_endpoint(devices, shared, AudioSource::System, None),
            )
        } else {
            shared.set_audio_available(AudioSource::Microphone, false);
            shared.set_audio_available(AudioSource::System, false);
            (None, None)
        };
        Self {
            microphone,
            system,
            mixer: Mixer::new(),
            segment: None,
            qpc_frequency: frequency,
        }
    }

    pub(super) const fn has_endpoints(&self) -> bool {
        self.microphone.is_some() || self.system.is_some()
    }

    pub(super) fn disable(&mut self, shared: &Shared) {
        self.microphone = None;
        self.system = None;
        shared.set_audio_available(AudioSource::Microphone, false);
        shared.set_audio_available(AudioSource::System, false);
    }

    pub(super) fn prepare_enabled(&mut self, shared: &Shared) {
        let status = shared.lock().audio;
        for (endpoint, source, muted) in [
            (
                &mut self.microphone,
                AudioSource::Microphone,
                status.microphone_muted,
            ),
            (&mut self.system, AudioSource::System, status.system_muted),
        ] {
            if !muted {
                update_endpoint(endpoint, shared, source, |endpoint| {
                    endpoint.prepare().map(|_| ())
                });
            }
        }
    }

    pub(super) fn clock(&self) -> Option<i64> {
        if !self.has_endpoints() {
            return None;
        }
        let mut counter = 0;
        // SAFETY: counter is writable storage. WASAPI reports this same clock in 100 ns units.
        unsafe { QueryPerformanceCounter(&raw mut counter) }.ok()?;
        let ticks = i128::from(counter) * i128::from(TICKS_PER_SECOND);
        i64::try_from(ticks / i128::from(self.qpc_frequency)).ok()
    }

    pub(super) fn begin(&mut self, shared: &Shared, clock: Option<i64>, media_time: i64) {
        let Some(clock) = clock else {
            return;
        };
        self.segment = Some(Segment {
            qpc_start: clock,
            media_start: ticks_to_frames(media_time),
        });
        self.collect(shared);
    }

    pub(super) fn collect(&mut self, shared: &Shared) {
        if let Some(segment) = self.segment {
            let muted = shared.lock().audio;
            let microphone_active = self.microphone.is_some() && !muted.microphone_muted;
            let system_active = self.system.is_some() && !muted.system_muted;
            let received_at = if microphone_active || system_active {
                self.clock()
                    .map_or(segment.media_start, |clock| segment.frame_at(clock))
            } else {
                segment.media_start
            };
            let mut pass = MixingPass {
                mixer: &mut self.mixer,
                segment,
                received_at,
                // Give the two sources equal headroom when both are enabled. A single source
                // retains its original level.
                divisor: if microphone_active && system_active {
                    2
                } else {
                    1
                },
            };
            collect_endpoint(
                &mut self.microphone,
                AudioSource::Microphone,
                muted.microphone_muted,
                shared,
                &mut pass,
            );
            collect_endpoint(
                &mut self.system,
                AudioSource::System,
                muted.system_muted,
                shared,
                &mut pass,
            );
        }
    }

    pub(super) fn pause(&mut self, shared: &Shared, media_end: i64) {
        if self.segment.is_none() {
            return;
        }
        self.collect(shared);
        self.segment = None;
        self.mixer.clear_after(ticks_to_frames(media_end));
        for (endpoint, source) in [
            (&mut self.microphone, AudioSource::Microphone),
            (&mut self.system, AudioSource::System),
        ] {
            update_endpoint(endpoint, shared, source, Endpoint::stop);
        }
    }

    pub(super) fn write_ready(
        &mut self,
        encoder: &Encoder,
        video_time: i64,
        flush: bool,
    ) -> Result<(), WindowsRecordingError> {
        if !encoder.has_audio() {
            return Ok(());
        }
        let ready = if flush {
            video_time
        } else {
            video_time.saturating_sub(MIX_LATENCY_TICKS)
        };
        let end = ticks_to_frames(ready);
        if end.saturating_sub(self.mixer.cursor) > RING_FRAMES {
            self.mixer.skip_to(end - RING_FRAMES);
            encoder.mark_audio_gap(frames_to_ticks(self.mixer.cursor))?;
        }
        let mut samples = [[0_i16; CHANNEL_COUNT]; BLOCK_FRAMES];
        while self.mixer.cursor < end {
            let remaining = usize::try_from(end - self.mixer.cursor).unwrap_or(BLOCK_FRAMES);
            if remaining < BLOCK_FRAMES && !flush {
                break;
            }
            let block = &mut samples[..remaining.min(BLOCK_FRAMES)];
            let time = frames_to_ticks(self.mixer.cursor);
            self.mixer.read(block);
            encoder.write_audio(time, frames_to_ticks(self.mixer.cursor) - time, block)?;
        }
        Ok(())
    }
}

fn open_endpoint(
    devices: &IMMDeviceEnumerator,
    shared: &Shared,
    source: AudioSource,
    device_id: Option<&str>,
) -> Option<Endpoint> {
    match Endpoint::probe(devices, source, device_id) {
        Ok(endpoint) => {
            shared.set_audio_available(source, true);
            Some(endpoint)
        }
        Err(error) => {
            report_unavailable(shared, source, &error);
            None
        }
    }
}

fn report_unavailable(shared: &Shared, source: AudioSource, error: &::windows::core::Error) {
    shared.set_audio_available(source, false);
    if std::env::var_os("RUNESHOT_RECORDING_TRACE").is_some_and(|value| value == "1") {
        eprintln!("RuneShot recording {source:?} audio unavailable: {error}");
    }
}

fn update_endpoint(
    endpoint: &mut Option<Endpoint>,
    shared: &Shared,
    source: AudioSource,
    operation: impl FnOnce(&mut Endpoint) -> ::windows::core::Result<()>,
) {
    if let Some(active) = endpoint
        && let Err(error) = operation(active)
    {
        *endpoint = None;
        report_unavailable(shared, source, &error);
    }
}

fn collect_endpoint(
    endpoint: &mut Option<Endpoint>,
    source: AudioSource,
    muted: bool,
    shared: &Shared,
    pass: &mut MixingPass<'_>,
) {
    update_endpoint(endpoint, shared, source, |endpoint| {
        if muted {
            endpoint.stop()
        } else {
            endpoint.read(pass)
        }
    });
}

struct MixingPass<'a> {
    mixer: &'a mut Mixer,
    segment: Segment,
    received_at: i64,
    divisor: i16,
}

struct Endpoint {
    device: IMMDevice,
    flags: u32,
    stream: Option<EndpointStream>,
}

impl Endpoint {
    fn probe(
        devices: &IMMDeviceEnumerator,
        source: AudioSource,
        device_id: Option<&str>,
    ) -> ::windows::core::Result<Self> {
        // SAFETY: the worker owns the COM MTA. These lookups do not open a capture stream.
        let (device, flags) = unsafe {
            match (source, device_id) {
                (AudioSource::System, _) => (
                    devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                ),
                (AudioSource::Microphone, None) => (
                    devices.GetDefaultAudioEndpoint(eCapture, eConsole)?,
                    AUDCLNT_STREAMFLAGS_NOPERSIST,
                ),
                (AudioSource::Microphone, Some(id)) => {
                    let id = HSTRING::from(id);
                    let device = devices.GetDevice(PCWSTR(id.as_ptr()))?;
                    if device.GetState()? != DEVICE_STATE_ACTIVE
                        || device.cast::<IMMEndpoint>()?.GetDataFlow()? != eCapture
                    {
                        return Err(Error::new(
                            E_INVALIDARG,
                            "Selected microphone is unavailable",
                        ));
                    }
                    (device, AUDCLNT_STREAMFLAGS_NOPERSIST)
                }
            }
        };
        Ok(Self {
            device,
            flags,
            stream: None,
        })
    }

    fn read(&mut self, pass: &mut MixingPass<'_>) -> ::windows::core::Result<()> {
        let stream = self.prepare()?;
        stream.start()?;
        stream.read(pass)
    }

    fn prepare(&mut self) -> ::windows::core::Result<&mut EndpointStream> {
        Ok(match &mut self.stream {
            Some(stream) => stream,
            slot => slot.insert(EndpointStream::open(&self.device, self.flags)?),
        })
    }

    fn stop(&mut self) -> ::windows::core::Result<()> {
        if let Some(stream) = &mut self.stream {
            stream.stop()?;
        }
        Ok(())
    }
}

struct EndpointStream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: u16,
    running: bool,
    timeline: PacketTimeline,
}

impl EndpointStream {
    fn open(device: &IMMDevice, flags: u32) -> ::windows::core::Result<Self> {
        // SAFETY: the worker owns the MTA, and the shared-mode conversion flags request the
        // PCM format supplied below. GetMixFormat returns one COM-allocated WAVEFORMATEX.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix_format = client.GetMixFormat()?;
            let (device_rate, channels) = if mix_format.is_null() {
                (SAMPLE_RATE, CHANNELS)
            } else {
                let mix = mix_format.read_unaligned();
                // Preserve a mono microphone's channel layout through WASAPI. Duplicate the
                // sample only at the stereo mixer, without relying on driver channel mapping.
                (
                    mix.nSamplesPerSec,
                    if flags == AUDCLNT_STREAMFLAGS_NOPERSIST && mix.nChannels == 1 {
                        1
                    } else {
                        CHANNELS
                    },
                )
            };
            CoTaskMemFree(Some(mix_format.cast()));
            let format = pcm_format(channels);
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                PACKET_BUFFER_TICKS,
                0,
                &raw const format,
                None,
            )?;
            let capture = client.GetService()?;
            Ok(Self {
                client,
                capture,
                channels,
                running: false,
                timeline: PacketTimeline::new((flags == AUDCLNT_STREAMFLAGS_LOOPBACK).then_some(
                    if device_rate == 0 {
                        SAMPLE_RATE
                    } else {
                        device_rate
                    },
                )),
            })
        }
    }

    fn start(&mut self) -> ::windows::core::Result<()> {
        if !self.running {
            // SAFETY: this worker initialized and exclusively controls the client.
            unsafe { self.client.Start() }?;
            self.running = true;
        }
        Ok(())
    }

    fn stop(&mut self) -> ::windows::core::Result<()> {
        if self.running {
            // SAFETY: no outstanding buffers are borrowed from this stopped client. Reset
            // discards everything queued during mute/pause before the next opt-in start.
            unsafe { self.client.Stop() }?;
            self.running = false;
            self.timeline.reset();
            unsafe { self.client.Reset() }?;
        }
        Ok(())
    }

    fn read(&mut self, pass: &mut MixingPass<'_>) -> ::windows::core::Result<()> {
        // SAFETY: WASAPI packet storage remains valid until ReleaseBuffer, called on this same
        // worker. The format is mono or interleaved stereo signed 16-bit little-endian PCM.
        unsafe {
            for _ in 0..MAX_PACKETS_PER_TICK {
                if self.capture.GetNextPacketSize()? == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                let mut clock = 0;
                let mut position = 0;
                self.capture.GetBuffer(
                    &raw mut data,
                    &raw mut frames,
                    &raw mut flags,
                    self.timeline
                        .loopback_rate
                        .is_some()
                        .then_some(&raw mut position),
                    Some(&raw mut clock),
                )?;
                if frames == 0 {
                    break;
                }
                let timestamp = (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0.cast_unsigned()
                    == 0)
                    .then(|| {
                        i64::try_from(clock)
                            .ok()
                            .map(|qpc| (position, pass.segment.frame_at(qpc)))
                    })
                    .flatten();
                let placement = self.timeline.place(
                    timestamp,
                    frames,
                    flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0.cast_unsigned() != 0,
                    pass.received_at.saturating_sub(i64::from(frames)),
                );
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned() != 0;
                if !silent && !data.is_null() {
                    if self.channels == 1 {
                        let samples =
                            slice::from_raw_parts(data.cast::<[u8; 2]>(), frames as usize);
                        pass.mix(placement, samples, |mono| [i16::from_le_bytes(mono); 2]);
                    } else {
                        let samples =
                            slice::from_raw_parts(data.cast::<[u8; 4]>(), frames as usize);
                        pass.mix(placement, samples, decode_stereo);
                    }
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

fn pcm_format(channels: u16) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: u16::try_from(WAVE_FORMAT_PCM).expect("PCM fits in a WORD"),
        nChannels: channels,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * u32::from(channels) * 2,
        nBlockAlign: channels * 2,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

impl Drop for EndpointStream {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[derive(Clone, Copy)]
struct Segment {
    qpc_start: i64,
    media_start: i64,
}

impl Segment {
    fn frame_at(self, qpc: i64) -> i64 {
        self.media_start
            .saturating_add(ticks_to_frames(qpc.saturating_sub(self.qpc_start)))
    }
}

/// QPC anchors both sources to video. Loopback uses its device counter to preserve holes when
/// playback stops. A microphone emits continuous PCM, and some drivers report a hardware
/// counter at a different rate from both the mix format and the converted samples.
struct PacketTimeline {
    loopback_rate: Option<u32>,
    anchor: Option<(u64, i64)>,
    last_device_position: Option<u64>,
    end: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PacketPlacement {
    start: i64,
    write_from: i64,
    frames: u32,
}

impl PacketTimeline {
    const fn new(loopback_rate: Option<u32>) -> Self {
        Self {
            loopback_rate,
            anchor: None,
            last_device_position: None,
            end: None,
        }
    }

    fn reset(&mut self) {
        *self = Self::new(self.loopback_rate);
    }

    fn place(
        &mut self,
        timestamp: Option<(u64, i64)>,
        frames: u32,
        discontinuity: bool,
        fallback: i64,
    ) -> PacketPlacement {
        let (start, correction) = match (timestamp, self.loopback_rate) {
            (Some((position, qpc)), Some(rate)) => {
                self.align_loopback(rate, position, qpc, frames, discontinuity)
            }
            (Some((_, qpc)), None) => {
                let end = self.end.unwrap_or(qpc);
                if discontinuity {
                    (end.max(qpc), 0)
                } else {
                    (end, drift_correction(end, qpc, frames))
                }
            }
            (None, _) => (self.end.unwrap_or(fallback), 0),
        };
        let write_from = self.end.unwrap_or(start).max(start);
        let frames = frames.saturating_add_signed(correction);
        self.end = Some(write_from.max(start.saturating_add(i64::from(frames))));
        PacketPlacement {
            start,
            write_from,
            frames,
        }
    }

    fn align_loopback(
        &mut self,
        device_rate: u32,
        position: u64,
        qpc_frame: i64,
        frames: u32,
        discontinuity: bool,
    ) -> (i64, i32) {
        let previous = self.last_device_position.replace(position);
        let projected = self.anchor.and_then(|(origin, media)| {
            if previous.is_some_and(|last_position| position < last_position) {
                return None;
            }
            let delta = i128::from(position.checked_sub(origin)?);
            let rate = i128::from(device_rate);
            let converted = (delta * i128::from(SAMPLE_RATE) + rate / 2) / rate;
            Some(media.saturating_add(i64::try_from(converted).ok()?))
        });
        let Some(projected) =
            projected.filter(|p| !discontinuity || p.abs_diff(qpc_frame) < BLOCK_FRAMES as u64)
        else {
            let start = match self.end {
                Some(end) if discontinuity || self.anchor.is_some() => end.max(qpc_frame),
                Some(end) => end, // Continue after a first packet carrying an invalid timestamp.
                None => qpc_frame,
            };
            self.anchor = Some((position, start));
            return (start, 0);
        };
        let end = self.end.unwrap_or(projected);
        let start = if !discontinuity && projected.abs_diff(end) <= 2 {
            end
        } else {
            projected
        };
        let correction = if start == end && !discontinuity {
            drift_correction(start, qpc_frame, frames)
        } else {
            0
        };
        if let Some((_, media)) = &mut self.anchor {
            *media = media.saturating_add(i64::from(correction));
        }
        (start, correction)
    }
}

// Steer slow endpoint drift with at most one interpolated frame per packet.
fn drift_correction(start: i64, qpc: i64, frames: u32) -> i32 {
    match qpc.saturating_sub(start) {
        error if frames > 2 && error > DRIFT_TOLERANCE => 1,
        error if frames > 2 && error < -DRIFT_TOLERANCE => -1,
        _ => 0,
    }
}

impl MixingPass<'_> {
    fn mix<T: Copy>(
        &mut self,
        placement: PacketPlacement,
        samples: &[T],
        decode: impl Fn(T) -> [i16; CHANNEL_COUNT],
    ) {
        let start = placement.write_from.max(self.segment.media_start);
        let skip = usize::try_from(start.saturating_sub(placement.start)).unwrap_or(usize::MAX);
        let frames = placement.frames as usize;
        let divisor = self.divisor;
        self.mixer.mix(start, frames.saturating_sub(skip), |index| {
            interpolate_pcm(samples, index + skip, frames, &decode).map(|value| value / divisor)
        });
    }
}

fn decode_stereo([ll, lh, rl, rh]: [u8; 4]) -> [i16; CHANNEL_COUNT] {
    [i16::from_le_bytes([ll, lh]), i16::from_le_bytes([rl, rh])]
}

fn interpolate_pcm<T: Copy>(
    samples: &[T],
    index: usize,
    frames: usize,
    decode: impl Fn(T) -> [i16; CHANNEL_COUNT],
) -> [i16; CHANNEL_COUNT] {
    if samples.len() == frames {
        return decode(samples[index]);
    }
    // A drift correction changes the packet by one frame. Keep both endpoints of the packet
    // intact and distribute the correction across its interior, avoiding a waveform step.
    let numerator = u64::try_from(index).unwrap() * u64::try_from(samples.len() - 1).unwrap();
    let span = u64::try_from(frames - 1).unwrap();
    let left = usize::try_from(numerator / span).unwrap();
    let right = (left + 1).min(samples.len() - 1);
    let weight = i64::try_from(numerator % span).unwrap();
    let span = i64::try_from(span).unwrap();
    let a = decode(samples[left]);
    let b = decode(samples[right]);
    std::array::from_fn(|channel| {
        let base = i64::from(a[channel]);
        let difference = i64::from(b[channel]) - base;
        i16::try_from(base + difference * weight / span).unwrap()
    })
}

struct Mixer {
    slots: Box<[[i32; CHANNEL_COUNT]]>,
    cursor: i64,
}

impl Mixer {
    fn new() -> Self {
        Self {
            slots: vec![[0; CHANNEL_COUNT]; usize::try_from(RING_FRAMES).unwrap()]
                .into_boxed_slice(),
            cursor: 0,
        }
    }

    fn mix(&mut self, start: i64, frames: usize, sample: impl Fn(usize) -> [i16; CHANNEL_COUNT]) {
        let start_frame = self.cursor.max(start);
        let end_frame = start
            .saturating_add(i64::try_from(frames).unwrap_or(i64::MAX))
            .min(self.cursor + RING_FRAMES);
        for frame in start_frame..end_frame {
            let slot = &mut self.slots[slot_index(frame)];
            let offset = usize::try_from(frame - start).expect("packet frame is in bounds");
            for (channel, input) in slot.iter_mut().zip(sample(offset)) {
                *channel += i32::from(input);
            }
        }
    }

    fn read(&mut self, output: &mut [[i16; CHANNEL_COUNT]]) {
        for frame in output {
            *frame = std::mem::take(&mut self.slots[slot_index(self.cursor)]).map(|value| {
                i16::try_from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap()
            });
            self.cursor += 1;
        }
    }

    fn skip_to(&mut self, frame: i64) {
        for position in self.cursor..frame.min(self.cursor + RING_FRAMES) {
            self.slots[slot_index(position)] = [0; CHANNEL_COUNT];
        }
        self.cursor = frame;
    }

    fn clear_after(&mut self, frame: i64) {
        for position in frame.max(self.cursor)..self.cursor + RING_FRAMES {
            self.slots[slot_index(position)] = [0; CHANNEL_COUNT];
        }
    }
}

fn slot_index(frame: i64) -> usize {
    usize::try_from(frame.rem_euclid(RING_FRAMES)).expect("ring index fits usize")
}

fn ticks_to_frames(ticks: i64) -> i64 {
    ticks.saturating_mul(i64::from(SAMPLE_RATE)) / TICKS_PER_SECOND
}

fn frames_to_ticks(frames: i64) -> i64 {
    frames.saturating_mul(TICKS_PER_SECOND) / i64::from(SAMPLE_RATE)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ::windows::Win32::Media::Audio::IAudioRenderClient;
    use std::time::{Duration, Instant};

    // A quiet stereo reference, rendered through the same default endpoint loopback records.
    pub(in super::super) struct TestTone {
        client: IAudioClient,
        render: IAudioRenderClient,
        capacity: u32,
        frame: u32,
    }

    impl TestTone {
        pub(in super::super) fn open() -> Self {
            let format = pcm_format(CHANNELS);
            // SAFETY: the test initialized COM and owns the shared-mode render stream.
            unsafe {
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
                let device = devices
                    .GetDefaultAudioEndpoint(eRender, eMultimedia)
                    .unwrap();
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                        PACKET_BUFFER_TICKS,
                        0,
                        &raw const format,
                        None,
                    )
                    .unwrap();
                let render = client.GetService().unwrap();
                let capacity = client.GetBufferSize().unwrap();
                let mut tone = Self {
                    client,
                    render,
                    capacity,
                    frame: 0,
                };
                tone.fill();
                tone.client.Start().unwrap();
                tone
            }
        }

        #[allow(clippy::cast_possible_truncation)] // The generated tone's peak is limited to 2500.
        pub(in super::super) fn fill(&mut self) {
            // SAFETY: WASAPI supplies one writable stereo PCM buffer until ReleaseBuffer.
            unsafe {
                let free = self.capacity - self.client.GetCurrentPadding().unwrap();
                if free == 0 {
                    return;
                }
                let data = self.render.GetBuffer(free).unwrap();
                let data = slice::from_raw_parts_mut(data.cast::<[u8; 4]>(), free as usize);
                for frame in data {
                    let phase = f64::from(self.frame % 192) * std::f64::consts::TAU / 192.0;
                    let left = (2500.0 * (3.0 * phase).sin()) as i16;
                    let right = (2500.0 * (5.0 * phase).sin()) as i16;
                    let [ll, lh] = left.to_le_bytes();
                    let [rl, rh] = right.to_le_bytes();
                    *frame = [ll, lh, rl, rh];
                    self.frame = self.frame.wrapping_add(1);
                }
                self.render.ReleaseBuffer(free, 0).unwrap();
            }
        }
    }

    impl Drop for TestTone {
        fn drop(&mut self) {
            // SAFETY: the test owns the stream and holds no outstanding render buffer.
            let _ = unsafe { self.client.Stop() };
        }
    }

    #[test]
    #[ignore = "plays a quiet, short synthetic tone on the default Windows endpoint"]
    fn native_loopback_preserves_a_continuous_stereo_signal() {
        use crate::recording::WindowsRecordingConfig;
        use crate::still_capture::native::RoApartment;

        let _apartment = RoApartment::initialize().unwrap();
        let shared = Shared::new(&WindowsRecordingConfig::default().with_audio(false, true));
        let mut audio = CaptureAudio::open(&shared, None);
        audio.prepare_enabled(&shared);
        let mut tone = TestTone::open();
        let start = Instant::now();
        audio.begin(&shared, audio.clock(), 0);
        let mut pcm = Vec::new();
        while start.elapsed() < Duration::from_secs(3) {
            tone.fill();
            audio.collect(&shared);
            let elapsed = i64::try_from(start.elapsed().as_nanos() / 100).unwrap();
            let end = ticks_to_frames(elapsed - MIX_LATENCY_TICKS);
            while end - audio.mixer.cursor >= 960 {
                let mut frames = [[0, 0]; 960];
                audio.mixer.read(&mut frames);
                pcm.extend(frames);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        audio.pause(&shared, 3 * TICKS_PER_SECOND);
        drop(tone);

        let middle = &pcm[12_000..pcm.len() - 4_800];
        for (channel, period) in [(0, 64), (1, 192)] {
            let (mut energy, mut residual) = (0.0, 0.0);
            for (now, before) in middle[period..].iter().zip(middle) {
                let now = f64::from(now[channel]);
                let before = f64::from(before[channel]);
                energy += now * now;
                residual += (now - before).powi(2);
            }
            let ratio = residual / energy;
            eprintln!(
                "loopback channel {channel}: peak {}, discontinuity energy {ratio:.5}",
                middle
                    .iter()
                    .map(|frame| frame[channel].unsigned_abs())
                    .max()
                    .unwrap()
            );
            assert!(
                energy > 0.0 && ratio < 0.03,
                "expected a continuous tone, residual {ratio:.5}"
            );
        }
    }

    #[test]
    #[ignore = "requires a native default Windows playback endpoint; audio stays in test memory"]
    fn native_system_loopback_starts_stops_and_resumes_independently_of_microphone() {
        use crate::recording::WindowsRecordingConfig;
        use crate::still_capture::native::RoApartment;

        let _apartment = RoApartment::initialize().unwrap();
        let shared = Shared::new(&WindowsRecordingConfig::default());
        let mut audio = CaptureAudio::open(&shared, None);
        let system_running = |audio: &CaptureAudio| {
            audio
                .system
                .as_ref()
                .unwrap()
                .stream
                .as_ref()
                .is_some_and(|stream| stream.running)
        };
        let microphone_open = |audio: &CaptureAudio| {
            audio
                .microphone
                .as_ref()
                .is_some_and(|microphone| microphone.stream.is_some())
        };
        audio.prepare_enabled(&shared);
        assert!(!system_running(&audio));
        assert!(!microphone_open(&audio));
        let clock = audio.clock();
        audio.begin(&shared, clock, 0);
        assert!(system_running(&audio));
        assert!(!microphone_open(&audio));

        shared.set_muted(AudioSource::System, true).unwrap();
        audio.collect(&shared);
        assert!(!system_running(&audio));
        shared.set_muted(AudioSource::System, false).unwrap();
        audio.collect(&shared);
        assert!(system_running(&audio));
        audio.pause(&shared, TICKS_PER_SECOND);
        assert!(!system_running(&audio));
        let clock = audio.clock();
        audio.begin(&shared, clock, TICKS_PER_SECOND);
        assert!(system_running(&audio));
        assert!(!microphone_open(&audio));
    }

    #[test]
    #[ignore = "measures a synthetic stereo fixture played by the native RuneShot preview"]
    fn native_preview_playback_reaches_default_output() {
        use crate::recording::WindowsRecordingConfig;
        use crate::still_capture::native::RoApartment;

        let _apartment = RoApartment::initialize().unwrap();
        let shared = Shared::new(&WindowsRecordingConfig::default().with_audio(false, true));
        let mut audio = CaptureAudio::open(&shared, None);
        // SAFETY: the test owns this MTA. Rune's playback uses the console output role.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            audio.system.as_mut().unwrap().device =
                devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
        }
        audio.prepare_enabled(&shared);
        audio.begin(&shared, audio.clock(), 0);
        let marker =
            std::env::var_os("RUNESHOT_TEST_PLAYBACK_READY").expect("loopback marker path");
        std::fs::write(marker, b"ready").unwrap();
        let start = Instant::now();
        let mut strongest = [0.0_f64; CHANNEL_COUNT];
        while start.elapsed() < Duration::from_secs(6) {
            audio.collect(&shared);
            let elapsed = i64::try_from(start.elapsed().as_nanos() / 100).unwrap();
            let end = ticks_to_frames(elapsed - MIX_LATENCY_TICKS);
            while end - audio.mixer.cursor >= i64::try_from(BLOCK_FRAMES).unwrap() {
                let mut block = [[0; CHANNEL_COUNT]; BLOCK_FRAMES];
                audio.mixer.read(&mut block);
                for (channel, frequency) in [(0, 750.0), (1, 1250.0)] {
                    #[allow(clippy::cast_precision_loss)]
                    let (real, imaginary) =
                        block
                            .iter()
                            .enumerate()
                            .fold((0.0, 0.0), |(re, im), (index, frame)| {
                                let phase = std::f64::consts::TAU * frequency * index as f64
                                    / f64::from(SAMPLE_RATE);
                                let value = f64::from(frame[channel]);
                                (re + value * phase.cos(), im + value * phase.sin())
                            });
                    strongest[channel] = strongest[channel].max(real.hypot(imaginary) / 480.0);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        eprintln!("750 Hz left / 1250 Hz right preview peaks: {strongest:?}");
        if std::env::var_os("RUNESHOT_TEST_PLAYBACK_MUTED").is_some() {
            assert!(
                strongest.into_iter().all(|peak| peak <= 10.0),
                "muted preview emitted audio"
            );
        } else {
            assert!(
                strongest.into_iter().all(|peak| peak > 10.0),
                "preview tone did not reach Windows playback"
            );
        }
    }

    #[test]
    #[ignore = "requires a connected Windows microphone and a short spoken sample; audio stays in memory"]
    fn native_selected_microphone_reaches_the_mixer() {
        use crate::recording::WindowsRecordingConfig;
        use crate::still_capture::native::RoApartment;

        let _apartment = RoApartment::initialize().unwrap();
        let name = std::env::var("RUNESHOT_TEST_MICROPHONE").ok();
        let devices = recording_microphones().unwrap();
        assert!(!devices.is_empty(), "no active capture endpoints");
        let selected = name.as_ref().map(|name| {
            devices
                .iter()
                .find(|device| device.name.contains(name))
                .expect("requested microphone")
        });
        let shared = Shared::new(&WindowsRecordingConfig::default().with_audio(true, false));
        let mut audio = CaptureAudio::open(&shared, selected.map(|device| device.id.as_str()));
        let microphone = audio.microphone.as_ref().expect("microphone available");
        // SAFETY: this COM endpoint is valid on the initialized test thread.
        let id = take_device_string(unsafe { microphone.device.GetId() }.unwrap());
        let device = devices.iter().find(|device| device.id == id).unwrap();
        if let Some(selected) = selected {
            assert_eq!(device.id, selected.id);
        }
        eprintln!(
            "Speak briefly into {}. Only peak and frame counts are reported.",
            device.name
        );
        audio.prepare_enabled(&shared);
        audio.begin(&shared, audio.clock(), 0);
        let start = Instant::now();
        let mut peak = 0;
        let mut nonzero = 0;
        let mut late_nonzero = 0;
        while start.elapsed() < Duration::from_secs(3) {
            audio.collect(&shared);
            let elapsed = i64::try_from(start.elapsed().as_nanos() / 100).unwrap();
            let end = ticks_to_frames(elapsed - MIX_LATENCY_TICKS);
            while end - audio.mixer.cursor >= i64::try_from(BLOCK_FRAMES).unwrap() {
                let after_startup = audio.mixer.cursor >= i64::from(SAMPLE_RATE);
                let mut block = [[0; CHANNEL_COUNT]; BLOCK_FRAMES];
                audio.mixer.read(&mut block);
                for frame in block {
                    peak = peak
                        .max(frame[0].unsigned_abs())
                        .max(frame[1].unsigned_abs());
                    nonzero += usize::from(frame != [0; CHANNEL_COUNT]);
                    late_nonzero += usize::from(after_startup && frame != [0; CHANNEL_COUNT]);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        eprintln!(
            "Microphone PCM peak {peak}, nonzero frames {nonzero}, after startup {late_nonzero}"
        );
        assert!(
            peak > 5 && late_nonzero >= BLOCK_FRAMES,
            "no sustained microphone signal reached the mixer"
        );
    }

    #[test]
    fn microphone_keeps_every_sample_when_hardware_and_pcm_clocks_run_at_different_rates() {
        let mut timeline = PacketTimeline::new(None);
        for packet in 0..400_u32 {
            let start = 120 + i64::from(packet * 480);
            let timestamp = start + i64::from(packet % 7) - 3;
            assert_eq!(
                timeline.place(
                    Some((u64::from(packet * 160), timestamp)),
                    480,
                    false,
                    start
                ),
                PacketPlacement {
                    start: start - 3,
                    write_from: start - 3,
                    frames: 480,
                },
            );
        }
        let gap = timeline.place(Some((0, 192_600)), 480, true, 192_600);
        assert_eq!(gap.start, 192_600);
        assert_eq!(gap.write_from, 192_600);
        let invalid = timeline.place(None, 480, false, 193_086);
        assert_eq!(invalid.start, 193_080);
    }

    #[test]
    fn mono_microphone_samples_are_written_to_both_stereo_channels() {
        let mut mixer = Mixer::new();
        let mut pass = MixingPass {
            mixer: &mut mixer,
            segment: Segment {
                qpc_start: 0,
                media_start: 0,
            },
            received_at: 0,
            divisor: 1,
        };
        let placement = PacketPlacement {
            start: 0,
            write_from: 0,
            frames: 3,
        };
        let mono = [(-200_i16).to_le_bytes(), 400_i16.to_le_bytes()];
        pass.mix(placement, &mono, |sample| [i16::from_le_bytes(sample); 2]);
        let mut block = [[0, 0]; 3];
        mixer.read(&mut block);
        assert_eq!(block, [[-200, -200], [100, 100], [400, 400]]);
    }

    #[test]
    fn mixer_inserts_silence_and_combines_sources_with_saturation() {
        let mut mixer = Mixer::new();
        mixer.mix(1, 2, |index| [[20_000, -20_000], [42, -23]][index]);
        mixer.mix(1, 1, |_| [20_000, -20_000]);
        let mut block = [[0, 0]; 4];
        mixer.read(&mut block);
        assert_eq!(block, [[0, 0], [i16::MAX, i16::MIN], [42, -23], [0, 0]]);
    }

    #[test]
    fn mixer_drops_out_of_window_frames_and_clears_reused_slots() {
        let mut mixer = Mixer::new();
        mixer.mix(-2, 3, |index| [[1, 2], [1, 2], [3, 4]][index]);
        mixer.mix(RING_FRAMES, 1, |_| [1, 2]);
        let mut block = [[0, 0]; 1];
        mixer.read(&mut block);
        assert_eq!(block, [[3, 4]]);
        mixer.skip_to(RING_FRAMES);
        mixer.read(&mut block);
        assert_eq!(block, [[0, 0]]);
        mixer.skip_to(1_000_000_000);
        mixer.read(&mut block);
        assert_eq!(block, [[0, 0]]);
    }

    #[test]
    fn audio_time_stays_on_the_video_clock_without_block_rounding_drift() {
        let half_hour = 30 * 60 * TICKS_PER_SECOND;
        assert_eq!(frames_to_ticks(ticks_to_frames(half_hour)), half_hour);
        let resumed = Segment {
            qpc_start: 2 * half_hour,
            media_start: ticks_to_frames(half_hour),
        };
        assert_eq!(resumed.frame_at(resumed.qpc_start), resumed.media_start);
        assert_eq!(
            resumed.frame_at(resumed.qpc_start + TICKS_PER_SECOND),
            resumed.media_start + i64::from(SAMPLE_RATE)
        );
        for frame in [1, 2, 1000, 48001] {
            let tick = frames_to_ticks(frame);
            assert!((tick - frames_to_ticks(ticks_to_frames(tick))).abs() <= 209);
        }
    }

    #[test]
    fn adjacent_device_packets_ignore_qpc_jitter_with_or_without_sample_rate_conversion() {
        for (rate, device_frames) in [(48_000, 480), (44_100, 441)] {
            let mut clock = PacketTimeline::new(Some(rate));
            for (index, jitter) in [0, 1, -2, 27, -26, 2, -1].into_iter().enumerate() {
                let index = u32::try_from(index).unwrap();
                let start = 120 + 480 * i64::from(index);
                let position = 7_000_000 + u64::from(index * device_frames);
                assert_eq!(
                    clock.place(Some((position, start + jitter)), 480, false, 0),
                    PacketPlacement {
                        start,
                        write_from: start,
                        frames: 480
                    },
                );
            }
        }
    }

    #[test]
    fn invalid_packet_timestamps_keep_samples_and_device_gaps_stay_on_the_timeline() {
        let mut clock = PacketTimeline::new(Some(SAMPLE_RATE));
        assert_eq!(clock.place(None, 480, true, 100).start, 100);
        assert_eq!(clock.place(Some((1000, 606)), 480, false, 0).start, 580);
        assert_eq!(clock.place(None, 480, false, 0).start, 1060);

        let duplicate = clock.place(Some((1480, 1059)), 480, false, 0);
        assert_eq!(duplicate.start, 1060);
        assert_eq!(duplicate.write_from, 1540);
        let gap = clock.place(Some((2440, 2021)), 480, true, 0);
        assert_eq!(gap.start, 2020);
        assert_eq!(gap.write_from, 2020);

        assert_eq!(clock.place(Some((0, 2512)), 480, true, 0).start, 2512);
        clock.reset();
        assert_eq!(
            clock.place(Some((480, 100_000)), 480, true, 0).start,
            100_000
        );
    }

    #[test]
    fn sustained_device_drift_is_corrected_without_packet_gaps() {
        for direction in [-1_i64, 1] {
            let mut clock = PacketTimeline::new(Some(SAMPLE_RATE));
            let mut expected_start = 0;
            let mut corrections = 0;
            for packet in 0..4000_u32 {
                let position = packet * 480;
                let qpc = i64::from(position) + direction * i64::from(packet / 8);
                let placed = clock.place(Some((u64::from(position), qpc)), 480, false, 0);
                assert_eq!(placed.start, expected_start);
                if placed.frames != 480 {
                    assert_eq!(i64::from(placed.frames) - 480, direction);
                    corrections += 1;
                }
                assert!(placed.start.abs_diff(qpc) <= DRIFT_TOLERANCE.unsigned_abs() + 1);
                expected_start += i64::from(placed.frames);
            }
            assert!(corrections > 0);
        }
    }

    fn stereo_pcm(left: i16, right: i16) -> [u8; 4] {
        let [ll, lh] = left.to_le_bytes();
        let [rl, rh] = right.to_le_bytes();
        [ll, lh, rl, rh]
    }

    #[test]
    fn fractional_correction_preserves_packet_endpoints() {
        let samples = [
            stereo_pcm(-120, 300),
            stereo_pcm(0, 150),
            stereo_pcm(120, 0),
        ];
        assert_eq!(interpolate_pcm(&samples, 0, 4, decode_stereo), [-120, 300]);
        assert_eq!(interpolate_pcm(&samples, 1, 4, decode_stereo), [-40, 200]);
        assert_eq!(interpolate_pcm(&samples, 3, 4, decode_stereo), [120, 0]);
        assert_eq!(interpolate_pcm(&samples, 1, 2, decode_stereo), [120, 0]);
    }

    #[test]
    fn both_sources_share_headroom_and_pause_discards_the_future_tail() {
        let mut mixer = Mixer::new();
        let mut pass = MixingPass {
            mixer: &mut mixer,
            segment: Segment {
                qpc_start: 0,
                media_start: 0,
            },
            received_at: 0,
            divisor: 2,
        };
        let placement = PacketPlacement {
            start: 0,
            write_from: 0,
            frames: 3,
        };
        let loud = [stereo_pcm(30_000, -30_000); 3];
        pass.mix(placement, &loud, decode_stereo);
        pass.mix(placement, &loud, decode_stereo);
        mixer.clear_after(2);
        let mut output = [[0, 0]; 3];
        mixer.read(&mut output);
        assert_eq!(output, [[30_000, -30_000], [30_000, -30_000], [0, 0]]);
    }
}
