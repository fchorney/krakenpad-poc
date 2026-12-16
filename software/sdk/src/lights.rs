//! The pad's light settings: colour correction and the underglow. The master
//! stores them and corrects every colour before it is shown, so programs send
//! colours as they mean them. Layout: `firmware/shared/lights.h`.

/// The config format of the light settings this SDK speaks.
pub(crate) const LIGHTS_VERSION: u8 = 1;
/// The block in bytes.
pub(crate) const LIGHTS_LEN: usize = 14;
/// Underglow groups per pad, numbered from the strip's connector end.
pub const UNDERGLOW_GROUPS: usize = 44;
/// Most saturation a [`Correction`] takes, in percent.
pub const SATURATION_MAX: u8 = 200;
/// Gamma a [`Correction`] takes, in tenths.
pub const GAMMA_MIN: u8 = 10;
pub const GAMMA_MAX: u8 = 40;

/// One colour correction. The default changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Correction {
    /// White balance: red, green, blue, 255 = as sent.
    pub gain: [u8; 3],
    /// Colour balance, percent: 100 = as sent, 0 = grey.
    pub saturation: u8,
    /// Gamma in tenths: 10 = 1.0 = as sent; higher darkens the middle.
    pub gamma: u8,
}

impl Default for Correction {
    fn default() -> Self {
        Correction {
            gain: [255; 3],
            saturation: 100,
            gamma: GAMMA_MIN,
        }
    }
}

impl Correction {
    pub fn is_valid(&self) -> bool {
        self.saturation <= SATURATION_MAX && (GAMMA_MIN..=GAMMA_MAX).contains(&self.gamma)
    }

    fn to_bytes(self) -> [u8; 5] {
        let [r, g, b] = self.gain;
        [r, g, b, self.saturation, self.gamma]
    }

    fn from_bytes(b: &[u8]) -> Self {
        Correction {
            gain: [b[0], b[1], b[2]],
            saturation: b[3],
            gamma: b[4],
        }
    }
}

/// Which colour each of the three bytes on the underglow's wire is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ByteOrder {
    Rgb,
    Rbg,
    Grb,
    Gbr,
    /// What the first pad's strips take.
    #[default]
    Brg,
    Bgr,
}

impl ByteOrder {
    pub const ALL: [ByteOrder; 6] = [
        ByteOrder::Rgb,
        ByteOrder::Rbg,
        ByteOrder::Grb,
        ByteOrder::Gbr,
        ByteOrder::Brg,
        ByteOrder::Bgr,
    ];
}

/// A pad's light settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lights {
    /// Applied to every colour the panels are sent.
    pub panels: Correction,
    /// Applied to the underglow.
    pub underglow: Correction,
    /// The colour the underglow shows from the master's boot, before
    /// correction. Off by default.
    pub underglow_color: [u8; 3],
    pub underglow_order: ByteOrder,
}

impl Lights {
    pub fn is_valid(&self) -> bool {
        self.panels.is_valid() && self.underglow.is_valid()
    }

    pub(crate) fn to_bytes(self) -> [u8; LIGHTS_LEN] {
        let mut b = [0; LIGHTS_LEN];
        b[..5].copy_from_slice(&self.panels.to_bytes());
        b[5..10].copy_from_slice(&self.underglow.to_bytes());
        b[10..13].copy_from_slice(&self.underglow_color);
        b[13] = self.underglow_order as u8;
        b
    }

    pub(crate) fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < LIGHTS_LEN {
            return None;
        }
        let l = Lights {
            panels: Correction::from_bytes(&b[..5]),
            underglow: Correction::from_bytes(&b[5..10]),
            underglow_color: [b[10], b[11], b[12]],
            underglow_order: *ByteOrder::ALL.get(b[13] as usize)?,
        };
        l.is_valid().then_some(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str) -> u32 {
        let h = include_str!("../../../firmware/shared/lights.h");
        let line = h
            .lines()
            .find(|l| {
                l.strip_prefix("#define ")
                    .is_some_and(|l| l.split_whitespace().next() == Some(name))
            })
            .unwrap_or_else(|| panic!("{name} in lights.h"));
        line.split_whitespace().nth(2).unwrap().parse().unwrap()
    }

    #[test]
    fn matches_the_firmware_header() {
        assert_eq!(header("KP_LIGHTS_VERSION"), LIGHTS_VERSION as u32);
        assert_eq!(header("KP_CORR_LEN"), 5);
        assert_eq!(header("KP_SAT_MAX"), SATURATION_MAX as u32);
        assert_eq!(header("KP_GAMMA_MIN"), GAMMA_MIN as u32);
        assert_eq!(header("KP_GAMMA_MAX"), GAMMA_MAX as u32);
    }

    #[test]
    fn the_block_round_trips() {
        let l = Lights {
            panels: Correction {
                gain: [250, 200, 180],
                saturation: 120,
                gamma: 22,
            },
            underglow_color: [1, 2, 3],
            underglow_order: ByteOrder::Grb,
            ..Default::default()
        };
        assert_eq!(
            l.to_bytes(),
            [250, 200, 180, 120, 22, 255, 255, 255, 100, 10, 1, 2, 3, 2]
        );
        assert_eq!(Lights::from_bytes(&l.to_bytes()), Some(l));
        let mut bad = l.to_bytes();
        bad[13] = 6;
        assert_eq!(Lights::from_bytes(&bad), None);
    }
}
