//! The Tester page (`docs/TESTER.md`): the timing core (one host clock, audio
//! output with a song clock, timestamped pad reports, `--timing-test`), and on
//! it the free loop, calibration, play, and each run's
//! log and report.
//!
//! Parts are adapted from DeadSync (GPL-3.0), commit `bacdc3e37`; each file
//! says which.

#[cfg(target_os = "macos")]
pub mod ab;
pub mod audio;
pub mod autoplay;
pub mod beats;
pub mod chart;
pub mod clock;
pub mod input;
pub mod judge;
pub mod patterns;
#[cfg(target_os = "macos")]
pub mod report;
pub mod rng;
#[cfg(target_os = "macos")]
pub mod session;
#[cfg(target_os = "macos")]
pub mod suggest;
pub mod synth;
pub mod timing_test;

#[cfg(target_os = "macos")]
pub mod engine;
#[cfg(target_os = "macos")]
mod notefield;
#[cfg(target_os = "macos")]
mod padview;
#[cfg(target_os = "macos")]
pub mod page;
#[cfg(target_os = "macos")]
mod play;

/// The page where the audio and input backends aren't built yet.
#[cfg(not(target_os = "macos"))]
pub mod page {
    #[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
    pub struct TesterSettings {}

    #[derive(Default)]
    pub struct TesterPage {
        pub settings: TesterSettings,
    }

    impl TesterPage {
        pub fn new(settings: TesterSettings, _sim: bool) -> Self {
            Self { settings }
        }

        pub fn stop(&mut self) {}

        pub fn full_window(&self) -> bool {
            false
        }

        pub fn show(&mut self, ui: &mut eframe::egui::Ui, _pads: &[krakenpad::Pad]) {
            ui.heading("Tester");
            ui.label("The tester is built for macOS only so far.");
        }
    }
}
