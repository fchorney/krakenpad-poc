//! How the SDK reaches a master: hidapi by default, a program's own HID layer
//! through [`Opener`], a fake master in tests.
//!
//! A program that already has a HID layer (deadsync does) builds the SDK with
//! `default-features = false`, implements [`Opener`] over its own layer and
//! gives it to [`Context::with_opener`](crate::Context::with_opener).

#[cfg(feature = "hidapi")]
use std::ffi::CString;

use crate::error::{Error, Result};
#[cfg(feature = "hidapi")]
use crate::protocol::{
    BOOTLOADER_PID, OUT_PACKET_MAX, OUT_PACKET_MIN, PID, PRODUCT, USAGE, USAGE_PAGE, VID,
    out_report_size,
};

/// The identifiers a transport needs to pick the right interfaces out of a
/// program's device list (`docs/USB_PROTOCOL.md`).
pub mod ids {
    pub use crate::protocol::{
        BOOTLOADER_PID, JOYSTICK_USAGE, JOYSTICK_USAGE_PAGE, OUT_PACKET_MAX, OUT_PACKET_MIN, PID,
        PRODUCT, USAGE, USAGE_PAGE, VID,
    };
    /// The size of an OUT packet to the master (1024 at High Speed, 64 at Full
    /// Speed), from the vendor interface's report descriptor: what
    /// [`Link::out_packet`](super::Link::out_packet) must return. None if the
    /// descriptor has no output report.
    pub use crate::protocol::out_report_size;
}

/// One open handle on a pad's vendor interface. Each pad has two: the reader
/// thread owns one, callers write through the other.
pub trait Link: Send {
    /// One packet into `buf`; Ok(0) if none arrived within `timeout_ms`.
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize>;
    /// One packet of [`Link::out_packet`] bytes, without the report ID.
    fn write(&mut self, packet: &[u8]) -> Result<()>;
    /// The size of a packet to the master: 1024 at High Speed, 64 at Full
    /// Speed, from the interface's report descriptor.
    fn out_packet(&self) -> usize;
}

pub trait Opener: Send {
    /// Paths of every KrakenPad vendor interface plugged in now.
    fn scan(&mut self) -> Vec<String>;
    /// The USB serial number of a path the last scan returned.
    fn serial(&mut self, _path: &str) -> Option<String> {
        None
    }
    /// The (reader, writer) pair for one path.
    fn open(&mut self, path: &str) -> Result<(Box<dyn Link>, Box<dyn Link>)>;
    /// Paths of every Teensy in its bootloader, as of this call.
    fn bootloaders(&mut self) -> Vec<String>;
    fn open_bootloader(&mut self, path: &str) -> Result<Box<dyn Bootloader>>;
    /// The joystick interface of the pad whose vendor interface is at `path`
    /// (the same USB device: match by serial number, or by parent), for
    /// [`Pad::watch_input`](crate::Pad::watch_input). A transport that can't
    /// open it leaves this as is, and `watch_input` reports that.
    fn open_joystick(&mut self, _path: &str) -> Result<Box<dyn InputLink>> {
        Err(Error::Hid(
            "this transport can't open the joystick interface".into(),
        ))
    }
}

/// One joystick input report, with the time the transport knew it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputReport {
    /// Bytes written into the caller's buffer.
    pub len: usize,
    /// When the report reached the host, on the clock handed to
    /// `watch_input`, if the transport knows it better than "now" (a kernel
    /// timestamp, for one). `None` has the SDK read the clock itself.
    pub at: Option<u64>,
}

/// The pad's joystick interface, open for reading.
pub trait InputLink: Send {
    /// One report into `buf`, report ID first; `None` if none arrived within
    /// `timeout_ms`. An error ends the watch (the pad is gone).
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<Option<InputReport>>;
}

/// PJRC's HalfKay, open for writing.
pub trait Bootloader: Send {
    /// One report, without the report ID. An error may only mean it is busy.
    fn write(&mut self, packet: &[u8]) -> Result<()>;
}

#[cfg(feature = "hidapi")]
struct HidBootloader(hidapi::HidDevice);

#[cfg(feature = "hidapi")]
impl Bootloader for HidBootloader {
    fn write(&mut self, packet: &[u8]) -> Result<()> {
        let mut out = vec![0; 1 + packet.len()];
        out[1..].copy_from_slice(packet);
        self.0.write(&out)?;
        Ok(())
    }
}

/// The SDK's own hidapi context. hidapi 2.6 allows several in one process, so
/// this doesn't clash with a game's other HID code.
#[cfg(feature = "hidapi")]
pub(crate) struct HidOpener {
    api: hidapi::HidApi,
}

#[cfg(feature = "hidapi")]
impl HidOpener {
    pub fn new() -> Result<Self> {
        Ok(HidOpener {
            api: hidapi::HidApi::new()?,
        })
    }
}

#[cfg(feature = "hidapi")]
impl Opener for HidOpener {
    fn scan(&mut self) -> Vec<String> {
        if self.api.refresh_devices().is_err() {
            return Vec::new();
        }
        self.api
            .device_list()
            .filter(|d| {
                d.vendor_id() == VID
                    && d.product_id() == PID
                    && d.usage_page() == USAGE_PAGE
                    && d.usage() == USAGE
                    && d.product_string() == Some(PRODUCT)
            })
            .map(|d| d.path().to_string_lossy().into_owned())
            .collect()
    }

    fn serial(&mut self, path: &str) -> Option<String> {
        self.api
            .device_list()
            .find(|d| d.path().to_string_lossy() == path)
            .and_then(|d| d.serial_number())
            .map(str::to_owned)
    }

    fn open(&mut self, path: &str) -> Result<(Box<dyn Link>, Box<dyn Link>)> {
        let c = CString::new(path).map_err(|_| Error::Hid("path contains NUL".into()))?;
        let reader = HidLink::open(&self.api, &c)?;
        let writer = HidLink::open(&self.api, &c)?;
        Ok((Box::new(reader), Box::new(writer)))
    }

    fn bootloaders(&mut self) -> Vec<String> {
        if self.api.refresh_devices().is_err() {
            return Vec::new();
        }
        let mut found: Vec<String> = self
            .api
            .device_list()
            .filter(|d| d.vendor_id() == VID && d.product_id() == BOOTLOADER_PID)
            .map(|d| d.path().to_string_lossy().into_owned())
            .collect();
        // hidapi may list one device once per usage.
        found.sort();
        found.dedup();
        found
    }

    fn open_bootloader(&mut self, path: &str) -> Result<Box<dyn Bootloader>> {
        let c = CString::new(path).map_err(|_| Error::Hid("path contains NUL".into()))?;
        Ok(Box::new(HidBootloader(self.api.open_path(&c)?)))
    }

    fn open_joystick(&mut self, path: &str) -> Result<Box<dyn InputLink>> {
        // The joystick is another interface of the same USB device: the one
        // with the same serial number, on the Generic Desktop page.
        let serial = self
            .serial(path)
            .ok_or_else(|| Error::Hid("the pad has no USB serial number".into()))?;
        let joy = self
            .api
            .device_list()
            .find(|d| {
                d.vendor_id() == VID
                    && d.product_id() == PID
                    && d.usage_page() == crate::protocol::JOYSTICK_USAGE_PAGE
                    && d.usage() == crate::protocol::JOYSTICK_USAGE
                    && d.serial_number() == Some(serial.as_str())
            })
            .map(|d| d.path().to_owned())
            .ok_or_else(|| Error::Hid("the pad's joystick interface isn't listed".into()))?;
        Ok(Box::new(HidInput(self.api.open_path(&joy)?)))
    }
}

#[cfg(feature = "hidapi")]
struct HidInput(hidapi::HidDevice);

#[cfg(feature = "hidapi")]
impl InputLink for HidInput {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<Option<InputReport>> {
        match self.0.read_timeout(buf, timeout_ms)? {
            0 => Ok(None),
            len => Ok(Some(InputReport { len, at: None })),
        }
    }
}

#[cfg(feature = "hidapi")]
struct HidLink {
    dev: hidapi::HidDevice,
    out_packet: usize,
    /// The report ID byte (0: the interface has none) and one packet.
    out: Vec<u8>,
}

#[cfg(feature = "hidapi")]
impl HidLink {
    fn open(api: &hidapi::HidApi, path: &std::ffi::CStr) -> Result<Self> {
        let dev = api.open_path(path)?;
        // HID allows report descriptors up to 4096 bytes; the master's is 29.
        let mut desc = vec![0u8; 4096];
        let n = dev.get_report_descriptor(&mut desc)?;
        let out_packet = out_report_size(&desc[..n])
            .filter(|s| (OUT_PACKET_MIN..=OUT_PACKET_MAX).contains(s))
            .ok_or_else(|| {
                Error::Hid("unexpected output report in the report descriptor".into())
            })?;
        Ok(HidLink {
            dev,
            out_packet,
            out: vec![0; 1 + out_packet],
        })
    }
}

#[cfg(feature = "hidapi")]
impl Link for HidLink {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize> {
        Ok(self.dev.read_timeout(buf, timeout_ms)?)
    }

    fn write(&mut self, packet: &[u8]) -> Result<()> {
        // The interface has no report IDs, so hidapi wants a 0 in front.
        self.out[1..].copy_from_slice(packet);
        self.dev.write(&self.out)?;
        Ok(())
    }

    fn out_packet(&self) -> usize {
        self.out_packet
    }
}
