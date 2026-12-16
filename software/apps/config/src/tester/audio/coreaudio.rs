//! CoreAudio output, adapted from DeadSync's
//! `deadlib-audio-backend-coreaudio` (GPL-3.0, commit `bacdc3e37`).
//!
//! As there: a shared-mode output unit at the device's own rate (nothing is
//! resampled), each buffer timed by the callback's hardware host time plus the
//! device latency, safety offset and stream latency. Different: a change of
//! output, rate or latency is reported by [`Output::changed`], for the caller
//! to reopen on, rather than followed while running.

use std::ptr::{NonNull, null};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::{
    audio_unit_from_device_id, get_default_device_id, get_device_name,
};
use coreaudio::audio_unit::render_callback::{self, data};
use coreaudio::audio_unit::{AudioUnit, Element, SampleFormat, Scope, StreamFormat};
use objc2_core_audio::{
    AudioDeviceID, AudioObjectGetPropertyData, AudioObjectPropertyAddress, AudioStreamID,
    kAudioDevicePropertyBufferFrameSize, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyLatency, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertySafetyOffset, kAudioDevicePropertyStreams,
    kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeAirPlay,
    kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE,
    kAudioHardwareNoError, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeOutput, kAudioStreamPropertyLatency,
};
use objc2_core_foundation::{CFRetained, CFString};

use super::{Anchor, Render};
use crate::tester::clock;

const CHANNELS: usize = 2;
/// Anchors waiting for the reader, about 11 s at 512 frames.
const ANCHORS: usize = 1024;

/// The default output device, as it is now.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    id: AudioDeviceID,
    pub name: String,
    /// Stays the same across reboots, for per-device settings.
    pub uid: String,
    pub sample_rate: u32,
    /// Device latency, safety offset and stream latency, in frames.
    pub latency_frames: u32,
    /// Bluetooth or AirPlay, whose delay moves too much to time against.
    pub wireless: bool,
}

impl Device {
    pub fn default_output() -> Result<Self, String> {
        let id = get_default_device_id(false).ok_or("no default output device")?;
        let transport = u32_property(
            id,
            kAudioDevicePropertyTransportType,
            kAudioObjectPropertyScopeGlobal,
        );
        let output = |selector| {
            u32_property(id, selector, kAudioObjectPropertyScopeOutput)
                .ok_or("the device gave no latency")
        };
        Ok(Self {
            id,
            name: get_device_name(id).unwrap_or_else(|_| format!("device {id}")),
            uid: device_uid(id)?,
            sample_rate: sample_rate(id)?,
            latency_frames: output(kAudioDevicePropertyLatency)?
                + output(kAudioDevicePropertySafetyOffset)?
                + stream_latency(id).unwrap_or(0),
            wireless: transport.is_some_and(|t| {
                [
                    kAudioDeviceTransportTypeBluetooth,
                    kAudioDeviceTransportTypeBluetoothLE,
                    kAudioDeviceTransportTypeAirPlay,
                ]
                .contains(&t)
            }),
        })
    }

    pub fn latency_ns(&self) -> u64 {
        u64::from(self.latency_frames) * 1_000_000_000 / u64::from(self.sample_rate)
    }
}

/// A running stream. Dropping it stops the sound.
pub struct Output {
    unit: AudioUnit,
    pub device: Device,
    pub buffer_frames: u32,
    anchors: rtrb::Consumer<Anchor>,
    lost: Arc<AtomicU64>,
}

impl Output {
    pub fn start(mut render: impl Render) -> Result<Self, String> {
        let device = Device::default_output()?;
        let mut unit = audio_unit_from_device_id(device.id, false)
            .map_err(|e| format!("can't open the output unit: {e}"))?;
        unit.set_stream_format(
            StreamFormat {
                sample_rate: f64::from(device.sample_rate),
                sample_format: SampleFormat::F32,
                flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
                channels: CHANNELS as u32,
            },
            Scope::Input,
            Element::Output,
        )
        .map_err(|e| format!("can't set the stream format: {e}"))?;
        let buffer_frames: u32 = unit
            .get_property(
                kAudioDevicePropertyBufferFrameSize,
                Scope::Global,
                Element::Output,
            )
            .map_err(|e| format!("can't read the buffer size: {e}"))?;

        let (mut tx, anchors) = rtrb::RingBuffer::new(ANCHORS);
        let lost = Arc::new(AtomicU64::new(0));
        let dropped = Arc::clone(&lost);
        let latency = device.latency_ns();
        let mut frame = 0u64;
        type Args = render_callback::Args<data::Interleaved<f32>>;
        unit.set_render_callback(move |args: Args| {
            let entered = clock::now();
            let host = args.time_stamp.mHostTime;
            let played = if host == 0 {
                entered
            } else {
                clock::from_mach(host)
            };
            render.render(args.data.buffer, CHANNELS, frame);
            let anchor = Anchor {
                frame,
                frames: args.num_frames as u32,
                heard: played + latency,
                sample_time: args.time_stamp.mSampleTime,
                lead: played as i64 - entered as i64,
                fallback: host == 0,
            };
            if tx.push(anchor).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
            frame += args.num_frames as u64;
            Ok(())
        })
        .map_err(|e| format!("can't set the render callback: {e}"))?;
        unit.start()
            .map_err(|e| format!("can't start the output: {e}"))?;
        Ok(Self {
            unit,
            device,
            buffer_frames,
            anchors,
            lost,
        })
    }

    /// The next callback's anchor not yet read.
    pub fn next_anchor(&mut self) -> Option<Anchor> {
        self.anchors.pop().ok()
    }

    /// Anchors thrown away because nothing read them in time.
    pub fn anchors_lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }

    /// The default output, its rate or its latency is no longer what the
    /// stream was opened with, so its times are wrong: reopen.
    pub fn changed(&self) -> bool {
        Device::default_output().is_ok_and(|now| now != self.device)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.unit.stop();
    }
}

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a property into `value`. `true` if CoreAudio filled all of it.
///
/// # Safety
/// `T` must be what the property holds, or an array's first element, and valid
/// for any bytes CoreAudio may write.
unsafe fn property<T>(object: u32, selector: u32, scope: u32, value: &mut T) -> bool {
    let address = address(selector, scope);
    let mut size = size_of::<T>() as u32;
    // SAFETY: the address is initialised, `size` bounds the write to `value`,
    // and nothing is kept after the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(value).cast(),
        )
    };
    status == kAudioHardwareNoError && size as usize == size_of::<T>()
}

fn u32_property(object: u32, selector: u32, scope: u32) -> Option<u32> {
    let mut value = 0u32;
    // SAFETY: a UInt32 property into a u32.
    unsafe { property(object, selector, scope, &mut value) }.then_some(value)
}

/// The first stream's latency.
fn stream_latency(device: AudioDeviceID) -> Option<u32> {
    let mut stream: AudioStreamID = 0;
    // SAFETY: CoreAudio cuts the stream list to the one element asked for.
    let found = unsafe {
        property(
            device,
            kAudioDevicePropertyStreams,
            kAudioObjectPropertyScopeOutput,
            &mut stream,
        )
    };
    if !found {
        return None;
    }
    u32_property(
        stream,
        kAudioStreamPropertyLatency,
        kAudioObjectPropertyScopeGlobal,
    )
}

fn sample_rate(device: AudioDeviceID) -> Result<u32, String> {
    let mut rate = 0f64;
    // SAFETY: a Float64 property into an f64.
    let found = unsafe {
        property(
            device,
            kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal,
            &mut rate,
        )
    };
    if !found || !rate.is_finite() || rate < 1.0 {
        return Err("the device gave no sample rate".into());
    }
    Ok(rate.round() as u32)
}

fn device_uid(device: AudioDeviceID) -> Result<String, String> {
    let mut uid: *mut CFString = std::ptr::null_mut();
    // SAFETY: the property is a CFStringRef, written into the pointer.
    let found = unsafe {
        property(
            device,
            kAudioDevicePropertyDeviceUID,
            kAudioObjectPropertyScopeGlobal,
            &mut uid,
        )
    };
    let uid = NonNull::new(uid)
        .filter(|_| found)
        .ok_or("the device gave no UID")?;
    // SAFETY: CoreAudio hands over one reference, released on drop.
    Ok(unsafe { CFRetained::from_raw(uid) }.to_string())
}
