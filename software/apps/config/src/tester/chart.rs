//! A chart: notes on the pad's nine panels.

/// Rows per beat, as in StepMania.
pub const ROWS_PER_BEAT: u32 = 48;

// Panels, as the joystick report numbers them.
pub const UL: u8 = 0;
pub const U: u8 = 1;
pub const UR: u8 = 2;
pub const L: u8 = 3;
pub const C: u8 = 4;
pub const R: u8 = 5;
pub const DL: u8 = 6;
pub const D: u8 = 7;
pub const DR: u8 = 8;

/// A panel's column and row from the centre.
pub fn position(panel: u8) -> (i8, i8) {
    ((panel % 3) as i8 - 1, (panel / 3) as i8 - 1)
}

/// The panels a chart uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Lanes {
    #[default]
    Four,
    Five,
    Nine,
}

impl Lanes {
    pub const ALL: [(Lanes, &str); 3] = [
        (Lanes::Four, "Four arrows"),
        (Lanes::Five, "Arrows and centre"),
        (Lanes::Nine, "All nine"),
    ];

    /// Left to right on the screen.
    pub fn panels(self) -> &'static [u8] {
        match self {
            Lanes::Four => &[L, D, U, R],
            Lanes::Five => &[L, D, C, U, R],
            Lanes::Nine => &[DL, L, UL, D, C, U, UR, R, DR],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Foot {
    Left,
    Right,
}

impl Foot {
    pub fn other(self) -> Self {
        match self {
            Foot::Left => Foot::Right,
            Foot::Right => Foot::Left,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Tap,
    /// Held until `end`, a row.
    Hold {
        end: u32,
    },
    Mine,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Note {
    /// From the start of the music.
    pub row: u32,
    pub panel: u8,
    pub kind: Kind,
    /// The foot the generator meant; none for a mine.
    pub foot: Option<Foot>,
}

/// ms from the start of the music.
pub fn row_ms(row: u32, bpm: f64) -> f64 {
    f64::from(row) * 60_000.0 / bpm / f64::from(ROWS_PER_BEAT)
}
