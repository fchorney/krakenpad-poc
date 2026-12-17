//! The Tester page (`docs/TESTER.md`): the timing core (one host clock, audio
//! output with a song clock, timestamped pad reports, `--timing-test`), and on
//! it the free loop, calibration, play, and each run's
//! log and report.
//!
//! Parts are adapted from DeadSync (GPL-3.0), commit `bacdc3e37`; each file
//! says which.

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod ab;
pub mod audio;
pub mod autoplay;
pub mod beats;
pub mod chart;
pub mod clock;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod devtime;
pub mod input;
pub mod judge;
pub mod patterns;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod report;
pub mod rng;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod session;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod suggest;
pub mod synth;
pub mod timing_test;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod engine;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod notefield;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod padview;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod page;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod play;

/// The page where the audio and input backends aren't built yet.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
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
            ui.label("The tester is built for macOS and Linux only.");
        }
    }
}
