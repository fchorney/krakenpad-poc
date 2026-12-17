use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// hidapi failed (open, read or write); the text is hidapi's.
    Hid(String),
    /// The pad is gone: unplugged, or closed while the call waited.
    Disconnected,
    /// No response in time.
    Timeout,
    /// The master sent something this SDK can't read.
    Protocol(&'static str),
    /// The master refused the command.
    Device { command: u8, reason: DeviceError },
    /// A channel breaks `release < press <= repress <= 1000`. Checked before
    /// sending.
    InvalidConfig { panel: u8, channel: u8 },
    /// A pad setting is out of range.
    InvalidSettings,
    /// The master speaks another config format version.
    ConfigVersion { master: u8, sdk: u8 },
    /// More than [`MAX_GROUPS`](crate::MAX_GROUPS) sensor groups, or a name
    /// over [`GROUP_NAME_LEN`](crate::GROUP_NAME_LEN) bytes.
    InvalidGroups,
    /// A light setting is out of range.
    InvalidLights,
    /// The master pushed the config, but its EEPROM read-back didn't match,
    /// so it won't survive a master reboot.
    SaveFailed,
    /// This pad is already updating.
    UpdateRunning,
    /// This many Teensys are in their bootloader, where a master update needs
    /// exactly one once the master has restarted.
    Bootloaders(usize),
}

/// Why the master refused a command (`docs/USB_PROTOCOL.md` → "As built").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    UnknownCommand,
    BadLength,
    /// Not now: a bus command during passthrough, for example.
    Busy,
    /// Not in this master firmware yet.
    Unsupported,
    /// A status this SDK doesn't know.
    Other(u8),
}

impl DeviceError {
    pub(crate) fn from_code(c: u8) -> Self {
        match c {
            1 => DeviceError::UnknownCommand,
            2 => DeviceError::BadLength,
            3 => DeviceError::Busy,
            4 => DeviceError::Unsupported,
            other => DeviceError::Other(other),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Hid(e) => write!(f, "HID error: {e}"),
            Error::Disconnected => f.write_str("pad disconnected"),
            Error::Timeout => f.write_str("no response from the pad in time"),
            Error::Protocol(what) => write!(f, "unexpected data from the pad: {what}"),
            Error::Device { command, reason } => {
                write!(f, "pad refused command {command:#04x}: {reason:?}")
            }
            Error::InvalidConfig { panel, channel } => {
                write!(
                    f,
                    "panel {panel} channel {channel}: needs release < press <= re-press <= 1000"
                )
            }
            Error::ConfigVersion { master, sdk } => {
                write!(
                    f,
                    "the master speaks config version {master}, this SDK {sdk}"
                )
            }
            Error::InvalidSettings => f.write_str("a pad setting is out of range"),
            Error::InvalidGroups => f.write_str("too many sensor groups, or a name too long"),
            Error::InvalidLights => f.write_str("a light setting is out of range"),
            Error::SaveFailed => f.write_str("config sent, but the master could not save it"),
            Error::UpdateRunning => f.write_str("an update is already running"),
            Error::Bootloaders(0) => f.write_str("no Teensy is in its bootloader"),
            Error::Bootloaders(n) => {
                write!(
                    f,
                    "{n} Teensy(s) already in the bootloader: update or unplug them first"
                )
            }
        }
    }
}

impl std::error::Error for Error {}

#[cfg(feature = "hidapi")]
impl From<hidapi::HidError> for Error {
    fn from(e: hidapi::HidError) -> Self {
        Error::Hid(e.to_string())
    }
}
