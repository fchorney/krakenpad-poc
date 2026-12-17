//! The context: finds pads, keeps them by player ID, and owns the event queue.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::error::{Error, Result};
use crate::events::{Event, EventQueue, RejectReason};
use crate::master_update::MasterSlot;
use crate::pad::{Pad, PadShared};
use crate::protocol::PROTOCOL_VERSION;
#[cfg(feature = "hidapi")]
use crate::transport::HidOpener;
use crate::transport::Opener;

/// How often the context looks for pads plugged in since.
#[cfg_attr(not(any(feature = "hidapi", test, feature = "sim")), allow(dead_code))]
pub(crate) const SCAN_INTERVAL: Duration = Duration::from_secs(1);
/// Player IDs 0–3 are P1–P4; 4–7 are reserved.
const MAX_PLAYERS: u8 = 4;

pub(crate) struct Shared {
    /// Registered pads, at most one per player ID.
    pads: Mutex<Vec<Arc<PadShared>>>,
    pub(crate) events: Arc<EventQueue>,
    /// Locked for each scan or open, never across a wait.
    pub(crate) opener: Arc<Mutex<Box<dyn Opener>>>,
    pub(crate) master: MasterSlot,
    /// Teensys in their bootloader, as of the last scan.
    pub(crate) bootloaders: AtomicUsize,
    stop: Mutex<bool>,
    stop_cv: Condvar,
}

impl Shared {
    fn stopped(&self) -> bool {
        *self.stop.lock().unwrap()
    }

    /// The connected pads, in player order.
    pub(crate) fn pads(&self) -> Vec<Pad> {
        let mut pads: Vec<Pad> = self
            .pads
            .lock()
            .unwrap()
            .iter()
            .filter(|p| !p.finished())
            .map(|p| Pad { inner: p.clone() })
            .collect();
        pads.sort_by_key(|p| p.player());
        pads
    }
}

/// One per program: it manages every pad (up to four, by the master's
/// player-ID DIP). A background thread finds pads as they are plugged in and
/// notices when they go; [`Event`]s report both. Safe to share between
/// threads. Dropping it closes every pad.
pub struct Context {
    pub(crate) shared: Arc<Shared>,
    manager: Option<JoinHandle<()>>,
}

impl Context {
    /// A context over the SDK's own hidapi transport.
    #[cfg(feature = "hidapi")]
    pub fn new() -> Result<Self> {
        Self::with_opener(Box::new(HidOpener::new()?), SCAN_INTERVAL)
    }

    /// A context over a transport of the program's own, for programs that
    /// have a HID layer already (see [`crate::transport`]). `interval` is how
    /// often it looks for pads plugged in since.
    pub fn with_opener(opener: Box<dyn Opener>, interval: Duration) -> Result<Self> {
        let shared = Arc::new(Shared {
            pads: Mutex::new(Vec::new()),
            events: Arc::new(EventQueue::new()),
            opener: Arc::new(Mutex::new(opener)),
            master: MasterSlot::default(),
            bootloaders: AtomicUsize::new(0),
            stop: Mutex::new(false),
            stop_cv: Condvar::new(),
        });
        let s = shared.clone();
        let manager = thread::Builder::new()
            .name("krakenpad-manager".into())
            .spawn(move || manager_loop(s, interval))
            .map_err(|e| Error::Hid(format!("could not start the manager thread: {e}")))?;
        Ok(Context {
            shared,
            manager: Some(manager),
        })
    }

    /// The connected pads, in player order.
    pub fn pads(&self) -> Vec<Pad> {
        self.shared.pads()
    }

    pub fn pad(&self, player: u8) -> Option<Pad> {
        self.pads().into_iter().find(|p| p.player() == player)
    }

    /// The next event, or None at once. About one lock when there is none, so
    /// calling it every frame costs nothing.
    pub fn poll_event(&self) -> Option<Event> {
        self.shared.events.poll()
    }

    /// The next event, waiting up to `timeout` for one. For a thread of the
    /// program's own that does nothing else.
    pub fn wait_event(&self, timeout: Duration) -> Option<Event> {
        self.shared.events.wait(timeout)
    }

    /// A function the SDK calls, on its own thread, each time events arrive:
    /// for posting a wake-up into a program's own event loop, which then
    /// drains [`Context::poll_event`]. It should only signal and return, and
    /// must not call back into the SDK. None removes it.
    pub fn set_wake(&self, wake: Option<Box<dyn Fn() + Send + Sync>>) {
        self.shared.events.set_wake(wake.map(Arc::from));
    }

    /// Events dropped because the queue was full (nobody was reading it).
    pub fn events_dropped(&self) -> u64 {
        self.shared
            .events
            .dropped
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        *self.shared.stop.lock().unwrap() = true;
        self.shared.stop_cv.notify_all();
        if let Some(m) = self.manager.take() {
            let _ = m.join();
        }
        for p in self.shared.pads.lock().unwrap().drain(..) {
            p.shutdown();
        }
    }
}

fn manager_loop(shared: Arc<Shared>, interval: Duration) {
    // Refused masters, by path, until unplugged; otherwise each scan would
    // refuse (and report) the same one again.
    let mut refused: HashSet<String> = HashSet::new();
    while !shared.stopped() {
        // Forget pads whose reader has ended; a replug is a new connect.
        let gone: Vec<Arc<PadShared>> = {
            let mut pads = shared.pads.lock().unwrap();
            let (gone, keep) = pads.drain(..).partition(|p| p.finished());
            *pads = keep;
            gone
        };
        for p in gone {
            p.shutdown();
        }

        let (found, waiting) = {
            let mut opener = shared.opener.lock().unwrap();
            let found = opener.scan();
            (found, opener.bootloaders().len())
        };
        shared.bootloaders.store(waiting, Ordering::Relaxed);
        refused.retain(|path| found.contains(path));
        let open: HashSet<String> = shared
            .pads
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.path.clone())
            .collect();
        for path in found {
            if shared.stopped() {
                break;
            }
            if !open.contains(&path) && !refused.contains(&path) && !connect(&shared, &path) {
                refused.insert(path);
            }
        }

        let stop = shared.stop.lock().unwrap();
        drop(
            shared
                .stop_cv
                .wait_timeout_while(stop, interval, |s| !*s)
                .unwrap(),
        );
    }
}

/// Opens, handshakes and registers one master. False if it was refused for
/// good (until replugged); a failure that may pass, such as a timeout while
/// the master is busy, returns true and is retried on the next scan.
fn connect(shared: &Shared, path: &str) -> bool {
    // Its own statement, so the opener is free during the handshake.
    let opened = shared.opener.lock().unwrap().open(path);
    let Ok((reader, writer)) = opened else {
        return true;
    };
    let Ok(pad) = PadShared::start(
        path,
        reader,
        writer,
        shared.events.clone(),
        shared.opener.clone(),
    ) else {
        return true;
    };
    if let Some(serial) = shared.opener.lock().unwrap().serial(path) {
        let _ = pad.serial.set(serial);
    }
    let info = match pad.handshake() {
        Ok(info) => info,
        Err(_) => {
            pad.shutdown();
            return true;
        }
    };

    let player = info.player_id;
    let mut pads = shared.pads.lock().unwrap();
    let reason = if info.protocol_version != PROTOCOL_VERSION {
        Some(RejectReason::Protocol {
            version: info.protocol_version,
        })
    } else if player >= MAX_PLAYERS {
        Some(RejectReason::ReservedPlayer)
    } else if pads
        .iter()
        .any(|p| p.player() == Some(player) && !p.finished())
    {
        Some(RejectReason::DuplicatePlayer)
    } else {
        None
    };
    if let Some(reason) = reason {
        drop(pads);
        pad.shutdown();
        let player = (!matches!(reason, RejectReason::Protocol { .. })).then_some(player);
        shared.events.push(Event::PadRejected { player, reason });
        shared.events.wake();
        return false;
    }
    // Listed and registered under one lock: a program reacting to
    // PadConnected finds the pad, and no listed pad lacks its player ID.
    pads.push(pad.clone());
    pad.register(player);
    drop(pads);
    shared.events.wake();
    true
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::config::{ChannelConfig, PadConfig};
    use crate::error::DeviceError;
    use crate::fake::{FakeBus, FakeMaster};
    use crate::input::Timestamps;
    use crate::master_update::{MasterImage, MasterUpdateStatus};
    use crate::messages::{ConfigState, LedFrame, LedMode};
    use crate::update::{PanelImage, PanelUpdate, UpdateError, UpdateOptions, UpdateStatus};

    const WAIT: Duration = Duration::from_secs(3);

    fn context(bus: &FakeBus) -> Context {
        Context::with_opener(Box::new(bus.opener()), Duration::from_millis(20)).unwrap()
    }

    fn next(ctx: &Context) -> Event {
        ctx.wait_event(WAIT).expect("an event")
    }

    /// Skips events until one matches.
    fn until(ctx: &Context, f: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + WAIT;
        loop {
            let e = ctx
                .wait_event(deadline.saturating_duration_since(Instant::now()))
                .expect("the event");
            if f(&e) {
                return e;
            }
        }
    }

    #[test]
    fn connects_with_a_complete_first_snapshot() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 1,
                present: 0b1_0111_1111,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 1 });
        let pad = ctx.pad(1).unwrap();
        assert_eq!(ctx.pads().len(), 1);
        let s = pad.snapshot();
        assert!(s.connected && s.panels[0].present && !s.panels[7].present);
        assert_eq!(s.panels[0].config_state, Some(ConfigState::Matches));
        assert_eq!(s.panels[7].config_state, Some(ConfigState::Absent));
        assert_eq!(pad.config(), Some(PadConfig::default()));
        assert_eq!(pad.info().firmware_version, (0, 1, 0));
    }

    #[test]
    fn stale_packets_from_before_the_open_are_ignored() {
        // A device-info response claiming player 3 under every transaction
        // ID, queued before the SDK opened the pad. The real one says 1.
        let bus = FakeBus::new();
        let mut master = FakeMaster {
            player: 1,
            ..Default::default()
        };
        for txn in 1..=255 {
            master.queue_stale_device_info(txn, 3);
        }
        bus.plug("a", master);
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 1 });
    }

    #[test]
    fn config_was_reset_follows_connected_once() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 0,
                was_reset: true,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 0 });
        assert_eq!(next(&ctx), Event::ConfigWasReset { player: 0 });
        // The master also sent its own reset event; the SDK doesn't repeat it.
        assert_eq!(ctx.wait_event(Duration::from_millis(200)), None);
    }

    #[test]
    fn queued_lights_are_applied_and_saved_once() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        until(&ctx, |e| matches!(e, Event::PadConnected { .. }));
        let pad = ctx.pad(0).unwrap();
        let mut lights = pad.lights().unwrap();
        assert_eq!(lights, crate::Lights::default());
        for red in 1..=20 {
            lights.underglow_color = [red, 0, 0];
            pad.queue_lights(&lights).unwrap();
        }
        assert_eq!(pad.lights(), Some(lights));
        until(&ctx, |e| *e == Event::ConfigSaved { player: 0 });
        bus.with("a", |m| {
            assert_eq!(&m.lights[10..13], &[20, 0, 0]);
            assert_eq!((m.lights_writes, m.config_writes), (1, 0));
        });
        assert!(!pad.config_pending());

        // A one-off colour isn't stored, and a new stored colour replaces it.
        pad.set_underglow(&[[1, 2, 3]; crate::UNDERGLOW_GROUPS])
            .unwrap();
        assert!(pad.underglow_overridden());
        assert_eq!(bus.with("a", |m| m.underglow.clone().unwrap().len()), 132);
        lights.panels.gamma = 22;
        pad.apply_lights(&lights).unwrap();
        assert!(pad.underglow_overridden());
        lights.underglow_color = [0, 9, 0];
        pad.apply_lights(&lights).unwrap();
        assert!(!pad.underglow_overridden());
        assert_eq!(pad.get_lights().unwrap(), lights);
        pad.restore_underglow().unwrap();

        lights.panels.gamma = 9;
        assert_eq!(pad.queue_lights(&lights), Err(crate::Error::InvalidLights));
    }

    #[test]
    fn sensor_groups_live_on_the_master() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        next(&ctx);
        let pad = ctx.pad(0).unwrap();
        assert_eq!(pad.sensor_groups(), Some(vec![]));
        let g = vec![crate::SensorGroup {
            name: "Heels".into(),
            sensors: 0b1100,
        }];
        pad.set_sensor_groups(&g).unwrap();
        assert_eq!(pad.sensor_groups(), Some(g.clone()));
        // The next program finds them on the pad. (The fake can't feed two at
        // once, so this one goes first.)
        drop((pad, ctx));
        let other = context(&bus);
        next(&other);
        assert_eq!(other.pad(0).unwrap().sensor_groups(), Some(g));
    }

    #[test]
    fn set_config_saves_and_reports_each_panel() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 2,
                present: 0b11,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        next(&ctx);
        let pad = ctx.pad(2).unwrap();
        let mut c = pad.get_config().unwrap();
        c.panels[1].channels[3] = ChannelConfig {
            press: 700,
            release: 450,
            repress: 960,
            populated: true,
            enabled: false,
        };
        pad.set_config(&c).unwrap();
        assert_eq!(pad.get_config().unwrap(), c);
        assert_eq!(pad.config(), Some(c));
        let e = until(&ctx, |e| {
            matches!(
                e,
                Event::ConfigResult {
                    panel: 1,
                    state: ConfigState::Matches,
                    ..
                }
            )
        });
        assert_eq!(
            e,
            Event::ConfigResult {
                player: 2,
                panel: 1,
                state: ConfigState::Matches,
                crc: c.panel_crc(1)
            }
        );
        assert_eq!(
            pad.snapshot().panels[1].config_state,
            Some(ConfigState::Matches)
        );

        c.panels[4].channels[0].release = 940;
        assert_eq!(
            pad.set_config(&c),
            Err(Error::InvalidConfig {
                panel: 4,
                channel: 0
            })
        );
        pad.reset_config().unwrap();
        assert_eq!(pad.get_config().unwrap(), PadConfig::default());
    }

    #[test]
    fn queued_configs_apply_at_once_and_save_once() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 0 });
        let pad = ctx.pad(0).unwrap();
        let mut c = PadConfig::default();
        for press in [940, 950, 960] {
            c.panels[4].channels[0].press = press;
            pad.queue_config(&c).unwrap();
            assert_eq!(pad.config(), Some(c));
            assert!(pad.config_pending());
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(bus.with("a", |m| PadConfig::from_bytes(&m.config)), Some(c));
        let applies = bus.with("a", |m| m.config_applies);
        assert!(
            (1..=2).contains(&applies),
            "{applies} applies for one burst"
        );
        assert_eq!(bus.with("a", |m| m.config_writes), 0, "saved too soon");
        assert!(pad.config_pending());
        assert!(pad.info().unsaved_edits);
        until(&ctx, |e| *e == Event::ConfigSaved { player: 0 });
        assert_eq!(bus.with("a", |m| m.config_writes), 1);
        assert!(!pad.config_pending());
        assert!(!pad.info().unsaved_edits);
        assert_eq!(pad.config(), Some(c));

        // One the master would refuse is refused at once.
        c.panels[0].channels[0].release = 2000;
        assert_eq!(
            pad.queue_config(&c),
            Err(crate::error::Error::InvalidConfig {
                panel: 0,
                channel: 0
            })
        );
    }

    #[test]
    fn flush_saves_a_queued_config_now_and_only_once() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 0 });
        let pad = ctx.pad(0).unwrap();
        let mut c = PadConfig::default();
        c.panels[1].channels[2].press = 950;
        pad.queue_config(&c).unwrap();
        pad.flush_config().unwrap();
        assert_eq!(bus.with("a", |m| m.config_writes), 1);
        assert_eq!(bus.with("a", |m| PadConfig::from_bytes(&m.config)), Some(c));
        assert!(!pad.config_pending());
        std::thread::sleep(Duration::from_millis(1300));
        assert_eq!(bus.with("a", |m| m.config_writes), 1, "saved twice");
        pad.flush_config().unwrap();
        assert_eq!(bus.with("a", |m| m.config_writes), 1);
    }

    #[test]
    fn a_failed_queued_edit_is_reported_and_config_reverts() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 0 });
        let pad = ctx.pad(0).unwrap();
        let mut c = PadConfig::default();
        c.panels[4].channels[3].press = 955;
        bus.unplug("a");
        pad.queue_config(&c).unwrap();
        until(&ctx, |e| *e == Event::ConfigSaveFailed { player: 0 });
        // Disconnected, or the write's own error if the reader hasn't noticed.
        assert!(pad.last_config_error().is_some());
        assert_eq!(pad.config(), Some(PadConfig::default()));
        assert!(!pad.config_pending());
    }

    #[test]
    fn telemetry_lands_in_the_snapshot() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 0,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        next(&ctx);
        let pad = ctx.pad(0).unwrap();
        assert_eq!(pad.snapshot().panels[4].sample, None);
        pad.set_telemetry(true).unwrap();
        bus.with("a", |m| {
            m.stream(4, [95, 4000, 99, 97], [95, 100, 99, 97], 0x02)
        });
        let deadline = Instant::now() + WAIT;
        while pad.snapshot().panels[4].sample.is_none() {
            assert!(Instant::now() < deadline, "no sample");
            thread::sleep(Duration::from_millis(5));
        }
        let s = pad.snapshot().panels[4].sample.unwrap();
        assert_eq!(
            (s.raw, s.tare, s.pressed, s.configured),
            ([95, 4000, 99, 97], [95, 100, 99, 97], 0x02, true)
        );
        assert_eq!(pad.stats().telemetry_samples, 1);
    }

    #[test]
    fn panel_presence_events() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 3,
                present: 0x1FF,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        next(&ctx);
        bus.with("a", |m| m.presence(6, false));
        assert_eq!(
            next(&ctx),
            Event::PanelPresence {
                player: 3,
                panel: 6,
                present: false
            }
        );
        assert!(!ctx.pad(3).unwrap().snapshot().panels[6].present);
    }

    #[test]
    fn refusals_timeouts_and_frames() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 0,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        next(&ctx);
        let pad = ctx.pad(0).unwrap();
        assert_eq!(
            pad.inner.command(0x55, &[], Duration::from_secs(1)),
            Err(Error::Device {
                command: 0x55,
                reason: DeviceError::UnknownCommand
            })
        );
        pad.set_led_mode(0x1FF, LedMode::Id, 3).unwrap();
        pad.zero_counters().unwrap();
        let t = pad.self_test().unwrap();
        assert!(t.all_in_place());
        let probe = pad.clock_probe().unwrap();
        assert!(probe.master_send_us >= probe.master_receive_us);
        let mut frame = LedFrame::new();
        frame.fill([0, 0, 64]);
        pad.send_led_frame(&frame).unwrap();
        pad.send_led_frame(&frame).unwrap();
        pad.zero_counters().unwrap(); // a command after the frames, so they are in
        assert_eq!(bus.with("a", |m| m.led_frames), 2);

        bus.with("a", |m| m.silent = true);
        assert_eq!(
            pad.inner.command(0x01, &[], Duration::from_millis(100)),
            Err(Error::Timeout)
        );
        bus.with("a", |m| m.silent = false);
        pad.device_info().unwrap();
        assert_eq!(
            pad.stats().stale_responses,
            0,
            "a silent master sends nothing late"
        );
    }

    #[test]
    fn packet_size_follows_the_usb_speed() {
        for (high_speed, speed, packets) in [
            (true, crate::UsbSpeed::High, vec![1024]),
            (false, crate::UsbSpeed::Full, vec![64; 12]),
        ] {
            let bus = FakeBus::new();
            bus.plug(
                "a",
                FakeMaster {
                    high_speed,
                    ..Default::default()
                },
            );
            let ctx = context(&bus);
            next(&ctx);
            let pad = ctx.pad(0).unwrap();
            assert_eq!(pad.info().usb_speed, speed);
            bus.with("a", |m| m.packets_from_host.clear());
            pad.send_led_frame(&LedFrame::new()).unwrap();
            assert_eq!(bus.with("a", |m| m.packets_from_host.clone()), packets);
        }
    }

    #[test]
    fn unplug_and_replug() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 1,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        next(&ctx);
        let pad = ctx.pad(1).unwrap();
        bus.unplug("a");
        assert_eq!(next(&ctx), Event::PadDisconnected { player: 1 });
        assert!(!pad.is_connected());
        assert_eq!(pad.get_config(), Err(Error::Disconnected));
        assert!(ctx.pad(1).is_none());
        bus.plug(
            "a",
            FakeMaster {
                player: 1,
                ..Default::default()
            },
        );
        assert_eq!(next(&ctx), Event::PadConnected { player: 1 });
        assert!(ctx.pad(1).unwrap().is_connected());
    }

    #[test]
    fn refuses_duplicate_and_reserved_players_and_other_protocols() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                player: 0,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        assert_eq!(next(&ctx), Event::PadConnected { player: 0 });
        bus.plug(
            "b",
            FakeMaster {
                player: 0,
                ..Default::default()
            },
        );
        assert_eq!(
            next(&ctx),
            Event::PadRejected {
                player: Some(0),
                reason: RejectReason::DuplicatePlayer
            }
        );
        bus.plug(
            "c",
            FakeMaster {
                player: 7,
                ..Default::default()
            },
        );
        assert_eq!(
            next(&ctx),
            Event::PadRejected {
                player: Some(7),
                reason: RejectReason::ReservedPlayer
            }
        );
        bus.plug(
            "d",
            FakeMaster {
                player: 1,
                protocol: 1,
                ..Default::default()
            },
        );
        assert_eq!(
            next(&ctx),
            Event::PadRejected {
                player: None,
                reason: RejectReason::Protocol { version: 1 }
            }
        );
        // Each refused once, not again on every scan.
        assert_eq!(ctx.wait_event(Duration::from_millis(200)), None);
        assert_eq!(ctx.pads().len(), 1);
    }

    #[test]
    fn wake_is_called_for_events() {
        let bus = FakeBus::new();
        let ctx = context(&bus);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        ctx.set_wake(Some(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        })));
        bus.plug(
            "a",
            FakeMaster {
                player: 0,
                ..Default::default()
            },
        );
        assert_eq!(next(&ctx), Event::PadConnected { player: 0 });
        assert!(calls.load(Ordering::SeqCst) >= 1);
    }

    fn update(
        bus: &FakeBus,
        options: UpdateOptions,
        cancel: bool,
    ) -> (Context, Pad, PanelImage, UpdateStatus) {
        let ctx = context(bus);
        until(&ctx, |e| matches!(e, Event::PadConnected { .. }));
        let pad = ctx.pad(0).unwrap();
        let image = PanelImage::new(crate::update::tests::image(20_001)).unwrap();
        pad.start_panel_update(&image, options).unwrap();
        assert_eq!(
            pad.start_panel_update(&image, options),
            Err(Error::UpdateRunning)
        );
        if cancel {
            pad.cancel_update();
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        while pad.update_status().unwrap().running() {
            assert!(Instant::now() < deadline, "update never finished");
            thread::sleep(Duration::from_millis(20));
        }
        let status = pad.update_status().unwrap();
        (ctx, pad, image, status)
    }

    #[test]
    fn an_update_lands_on_the_selected_panels_despite_lost_blocks() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                present: 0x0FF,
                drop_every: Some(50),
                ..Default::default()
            },
        );
        let options = UpdateOptions {
            panels: 0x1FD,
            force: false,
        };
        let (ctx, _pad, image, s) = update(&bus, options, false);
        assert_eq!(s.result, Some(Ok(())));
        assert_eq!(s.blocks_sent, s.blocks);
        assert_eq!(s.panels[0], PanelUpdate::Installed);
        assert_eq!(s.panels[1], PanelUpdate::Unknown, "not selected");
        assert_eq!(s.panels[8], PanelUpdate::NoReply);
        bus.with("a", |m| {
            assert!(!m.passthrough);
            for (i, b) in m.boot.iter().enumerate() {
                let want = if i == 1 || i == 8 { 0 } else { image.crc32() };
                assert_eq!(b.app_crc, want, "panel {i}");
                assert!(!b.held, "panel {i} released");
            }
        });
        until(&ctx, |e| {
            matches!(
                e,
                Event::UpdateFinished {
                    player: 0,
                    ok: true
                }
            )
        });
    }

    #[test]
    fn panels_already_on_the_image_are_left_alone() {
        let bus = FakeBus::new();
        let crc = PanelImage::new(crate::update::tests::image(20_001))
            .unwrap()
            .crc32();
        let mut m = FakeMaster::default();
        m.boot.iter_mut().for_each(|b| b.app_crc = crc);
        bus.plug("a", m);
        let (_ctx, _pad, _image, s) = update(&bus, UpdateOptions::default(), false);
        assert_eq!(s.result, Some(Ok(())));
        assert_eq!(s.panels, [PanelUpdate::UpToDate; 9]);
        assert_eq!(s.blocks_sent, 0);
        bus.with("a", |m| assert!(m.boot.iter().all(|b| !b.held)));
    }

    #[test]
    fn cancelling_releases_the_panels_unchanged() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let (_ctx, _pad, _image, s) = update(&bus, UpdateOptions::default(), true);
        assert_eq!(s.result, Some(Err(UpdateError::Cancelled)));
        assert!(!s.committed);
        bus.with("a", |m| {
            assert!(!m.passthrough);
            assert!(m.boot.iter().all(|b| !b.held && b.app_crc == 0));
        });
    }

    #[test]
    fn a_failure_after_the_commit_leaves_every_panel_held() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                copy_fails: Some(4),
                ..Default::default()
            },
        );
        let (_ctx, _pad, _image, s) = update(&bus, UpdateOptions::default(), false);
        assert!(s.committed);
        assert!(matches!(
            s.result,
            Some(Err(UpdateError::Panel { panel: 4, .. }))
        ));
        bus.with("a", |m| {
            assert!(!m.passthrough);
            assert!(m.boot.iter().all(|b| b.held));
        });
    }

    #[test]
    fn no_panels_is_an_error() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                present: 0,
                ..Default::default()
            },
        );
        let (_ctx, _pad, _image, s) = update(&bus, UpdateOptions::default(), false);
        assert_eq!(s.result, Some(Err(UpdateError::NoPanels)));
    }

    fn master_update(ctx: &Context, player: Option<u8>) -> MasterUpdateStatus {
        let image = MasterImage::from_hex(crate::master_update::tests::hex().as_bytes()).unwrap();
        ctx.start_master_update(player, &image).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while ctx.master_update_status().unwrap().running() {
            assert!(Instant::now() < deadline, "update never finished");
            thread::sleep(Duration::from_millis(10));
        }
        ctx.master_update_status().unwrap()
    }

    #[test]
    fn a_master_update_writes_the_image_and_the_pad_comes_back() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                busy_writes: 3,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        until(&ctx, |e| matches!(e, Event::PadConnected { .. }));
        let s = master_update(&ctx, Some(0));
        assert_eq!(s.result, Some(Ok(0x0DDB_A115)));
        assert_eq!(s.blocks_written, s.blocks);
        bus.with("a", |m| {
            let at: Vec<u8> = m.flashed.iter().map(|p| p[1]).collect();
            assert_eq!(at, [0x00, 0x10, 0x18]);
        });
        until(&ctx, |e| {
            matches!(e, Event::MasterUpdateFinished { ok: true })
        });
        assert_eq!(ctx.pad(0).unwrap().info().build_tag, 0x0DDB_A115);
    }

    fn waiting(ctx: &Context, n: usize) {
        let deadline = Instant::now() + WAIT;
        while ctx.bootloaders_waiting() != n {
            assert!(Instant::now() < deadline, "never saw {n} bootloaders");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_master_already_in_its_bootloader_can_be_written() {
        let bus = FakeBus::new();
        bus.plug(
            "a",
            FakeMaster {
                in_bootloader: true,
                ..Default::default()
            },
        );
        let ctx = context(&bus);
        waiting(&ctx, 1);
        assert_eq!(master_update(&ctx, None).result, Some(Ok(0x0DDB_A115)));
    }

    #[test]
    fn a_master_update_needs_exactly_one_bootloader() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        until(&ctx, |e| matches!(e, Event::PadConnected { .. }));
        let image = MasterImage::from_hex(crate::master_update::tests::hex().as_bytes()).unwrap();
        assert_eq!(
            ctx.start_master_update(None, &image),
            Err(Error::Bootloaders(0))
        );
        bus.plug(
            "b",
            FakeMaster {
                in_bootloader: true,
                ..Default::default()
            },
        );
        waiting(&ctx, 1);
        assert_eq!(
            ctx.start_master_update(Some(0), &image),
            Err(Error::Bootloaders(1))
        );
        assert_eq!(ctx.master_update_status(), None);
        bus.with("a", |m| assert!(!m.in_bootloader, "not restarted"));
    }

    fn host_ns() -> u64 {
        use std::sync::LazyLock;
        static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
        EPOCH.elapsed().as_nanos() as u64 + 1_000_000_000
    }

    /// The joystick report's changes, with the master's edge stamping them in
    /// Pad mode and not in Report mode, and one change with no edge.
    #[test]
    fn watch_input_stamps_changes_by_the_pad_when_it_can() {
        let bus = FakeBus::new();
        bus.plug("a", FakeMaster::default());
        let ctx = context(&bus);
        until(&ctx, |e| matches!(e, Event::PadConnected { .. }));
        let pad = ctx.pads().remove(0);

        // Report mode: the report's own time, and no edge stream.
        let (w, rx) = pad.watch_input(host_ns, Timestamps::Report).unwrap();
        assert!(!bus.with("a", |m| m.edges_on));
        // The first report is the starting state (a heartbeat, on the real
        // master), never a change.
        bus.with("a", |m| {
            m.joystick.push_back([1, 0, 0, 0]);
            m.joystick_change(3, true);
        });
        let c = rx.recv_timeout(WAIT).unwrap();
        assert_eq!((c.panel, c.down, c.pad_stamped), (3, true, false));
        drop(w);

        // Pad mode.
        bus.with("a", |m| {
            m.joystick.clear();
            m.joy_mask = 0;
        });
        let (w, rx) = pad.watch_input(host_ns, Timestamps::Pad).unwrap();
        assert!(bus.with("a", |m| m.edges_on));
        // The first report is the starting state, never a change.
        bus.with("a", |m| m.joystick.push_back([1, 0, 0, 0]));
        let deadline = Instant::now() + WAIT;
        while w.sync_quality().bursts == 0 {
            assert!(Instant::now() < deadline, "no clock match");
            thread::sleep(Duration::from_millis(1));
        }
        // The probe's reply carried clock_us 10_000 (+6 at its midpoint), so
        // an edge stamped 10_006 is the host time of that probe: a moment ago.
        let before = host_ns();
        bus.with("a", |m| {
            m.clock_us = 10_006;
            m.edge(5, true);
            m.joystick_change(5, true);
        });
        let c = rx.recv_timeout(WAIT).unwrap();
        assert_eq!((c.panel, c.down, c.pad_stamped), (5, true, true));
        assert!(c.at < before, "stamped by the pad, in the past");
        // A release with no edge goes out with the report's time, after the
        // wait.
        let t = host_ns();
        bus.with("a", |m| m.joystick_change(5, false));
        let c = rx.recv_timeout(WAIT).unwrap();
        assert_eq!((c.panel, c.down, c.pad_stamped), (5, false, false));
        assert!(c.at >= t);
        assert_eq!(w.unmatched(), (1, 2));
    }
}
