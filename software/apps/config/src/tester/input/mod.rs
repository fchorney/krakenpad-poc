//! The pad's joystick reports, each with the time the kernel received it.
//!
//! The report is `[1] [panels 0-7] [panel 8 + pad bits] [sequence]`
//! (`docs/USB_PROTOCOL.md`). The sequence counts changes of the panels, and
//! an unchanged report repeats every 10 ms.

#[cfg(target_os = "linux")]
pub mod evdev;
#[cfg(target_os = "macos")]
pub mod iohid;

/// This platform's reader.
#[cfg(target_os = "linux")]
pub use self::evdev as backend;
#[cfg(target_os = "macos")]
pub use self::iohid as backend;

/// One report from a pad.
#[derive(Clone, Debug)]
pub struct Report {
    /// The pad's USB serial number.
    pub serial: std::sync::Arc<str>,
    /// When the kernel received it, on the host clock ([`super::clock`]).
    pub at: u64,
    /// When this process was handed it.
    pub received: u64,
    /// Bit per panel, UL first.
    pub mask: u16,
    pub seq: u8,
}

#[derive(Clone, Debug)]
pub enum Event {
    Connected(std::sync::Arc<str>),
    Disconnected(std::sync::Arc<str>),
    Report(Report),
}

/// The panels and sequence number of a joystick report. evdev takes the
/// report apart itself, so only the other platforms need this.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn decode(report: &[u8]) -> Option<(u16, u8)> {
    match *report {
        [1, low, high, seq] => Some(((u16::from(low) | u16::from(high) << 8) & 0x1FF, seq)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_the_nine_panels_and_drops_the_pad_bits() {
        assert_eq!(super::decode(&[1, 0x81, 0xFF, 7]), Some((0x181, 7)));
        assert_eq!(super::decode(&[2, 0, 0, 0]), None);
        assert_eq!(super::decode(&[1, 0, 0]), None);
    }
}
