//! The KrakenPad config app (`docs/HOST_SOFTWARE.md` → "Config app").
//!
//!     cargo run -p krakenpad-config                (from software/)
//!     cargo run -p krakenpad-config -- --sim       (simulated pads, no hardware)
//!     cargo run --release -p krakenpad-config -- --timing-test [seconds]

mod app;
mod files;
mod groups;
mod lights;
mod overview;
mod presets;
mod sensors;
mod sim_window;
mod tester;
mod timing;
mod updates;
mod worker;

use eframe::egui;
use krakenpad::sim::{SimPad, Simulator};

fn main() -> eframe::Result {
    let mut sim = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--sim" => sim = Some(demo_pads()),
            "--timing-test" => {
                let seconds = args.next().map_or(Ok(30), |s| s.parse());
                let Ok(seconds) = seconds else { usage() };
                if let Err(e) = tester::timing_test::run(seconds) {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
                return Ok(());
            }
            _ => usage(),
        }
    }
    // Before the event loop starts: on macOS, hidapi's enumeration runs the
    // calling thread's run loop, and from inside winit's event handling (where
    // eframe builds the app) that re-enters winit, which panics.
    let sdk = match &sim {
        Some(s) => s.context(),
        None => krakenpad::Context::new(),
    };
    let title = if sim.is_some() {
        "KrakenPad Config (simulated pads)"
    } else {
        "KrakenPad Config"
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1250.0, 860.0])
            .with_min_inner_size([1150.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "KrakenPad Config",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, sdk, sim)))),
    )
}

fn usage() -> ! {
    eprintln!("usage: krakenpad-config [--sim | --timing-test [seconds]]");
    std::process::exit(2);
}

/// Two pads to build the window against: P1 as it should be, and P2 with
/// things to show: Full Speed, DR not answering, sensors only on the five
/// panels the bench pad has them on, and a master that lost its config.
fn demo_pads() -> Simulator {
    let sim = Simulator::new();
    sim.plug(SimPad::default());
    // A foot resting on P1's C, so the sensor bars show something.
    sim.set_load(0, 4, [300, 220, 260, 180]);
    let mut sensors = [0; 9];
    for p in [1, 3, 4, 5, 7] {
        sensors[p] = 0x0F;
    }
    sim.plug(SimPad {
        player: 1,
        high_speed: false,
        panels: 0x0FF,
        sensors,
        config_was_reset: true,
    });
    sim
}
