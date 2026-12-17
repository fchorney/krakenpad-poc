//! A pretend master for tests: the framing and byte layouts of
//! `firmware/master/master.ino` → "USB vendor interface", with no bus behind
//! it. It shares the SDK's reading of the protocol, so it can't catch a
//! misreading of the firmware; the bench does that (`docs/HOST_SOFTWARE.md`).
//! Also behind the simulated pads (`sim.rs`), which use only part of it.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{BLOCK_LEN, CONFIG_VERSION, PANEL_LEN, PadConfig, SET_LEN};
use crate::error::{Error, Result};
use crate::groups::GROUPS_LEN;
use crate::lights::{LIGHTS_LEN, LIGHTS_VERSION, Lights, UNDERGLOW_GROUPS};
use crate::protocol::{
    self, Feed, IN_PACKET, KIND_CMD, KIND_EVENT, KIND_RESP, KIND_STREAM, OUT_PACKET_MAX,
    OUT_PACKET_MIN, RESP_ERROR, Reassembler, STREAM_EDGES, STREAM_FSR, cmd, evt,
};
use crate::transport::{Bootloader, InputLink, InputReport, Link, Opener};

pub(crate) struct FakeMaster {
    pub player: u8,
    /// Bit n = panel n answering.
    pub present: u16,
    pub was_reset: bool,
    pub protocol: u8,
    /// Enumerated at High Speed (1024-byte packets from the host) or Full
    /// Speed (64).
    pub high_speed: bool,
    /// Stop answering commands.
    pub silent: bool,
    pub led_frames: usize,
    /// Saves: Set config, and Save config with something to save.
    pub config_writes: usize,
    /// Apply config commands taken.
    pub config_applies: usize,
    pub unsaved: bool,
    // Internal; visible only so tests can write `..Default::default()`.
    pub config: [u8; BLOCK_LEN],
    pub groups: [u8; GROUPS_LEN],
    pub lights: [u8; LIGHTS_LEN],
    pub lights_unsaved: bool,
    pub lights_writes: usize,
    /// A host's underglow frame, shown in place of the stored colour.
    pub underglow: Option<Vec<u8>>,
    pub host_seen: bool,
    pub stream_on: bool,
    pub edges_on: bool,
    pub unplugged: bool,
    pub clock_us: u32,
    /// Joystick reports not yet read, and the state they describe.
    pub joystick: VecDeque<[u8; 4]>,
    pub joy_mask: u16,
    pub joy_seq: u8,
    pub to_host: VecDeque<Vec<u8>>,
    /// Packets the host wrote, by size: a check that it used the right one.
    pub packets_from_host: Vec<usize>,
    pub reassembler: Reassembler,
    pub passthrough: bool,
    pub boot: [FakeBoot; 9],
    /// Lose every nth `'D'` block once, as a noisy bus would.
    pub drop_every: Option<usize>,
    /// The panel whose install fails.
    pub copy_fails: Option<u8>,
    pub blocks_seen: usize,
    pub build_tag: u32,
    /// Restarted into the Teensy's bootloader.
    pub in_bootloader: bool,
    /// What the bootloader took.
    pub flashed: Vec<Vec<u8>>,
    /// Bootloader writes that fail before one is taken, as while erasing.
    pub busy_writes: usize,
}

/// A panel's bootloader, as much of it as an update needs.
#[derive(Clone, Default)]
pub(crate) struct FakeBoot {
    pub held: bool,
    pub state: u8,
    pub app_len: u32,
    pub app_crc: u32,
    len: u32,
    crc: u32,
    blocks: Vec<Option<Vec<u8>>>,
}

impl Default for FakeMaster {
    fn default() -> Self {
        FakeMaster {
            player: 0,
            present: 0x1FF,
            was_reset: false,
            protocol: protocol::PROTOCOL_VERSION,
            high_speed: true,
            silent: false,
            led_frames: 0,
            config_writes: 0,
            config_applies: 0,
            unsaved: false,
            config: PadConfig::default().to_bytes(),
            groups: [0; GROUPS_LEN],
            lights: Lights::default().to_bytes(),
            lights_unsaved: false,
            lights_writes: 0,
            underglow: None,
            host_seen: false,
            stream_on: false,
            edges_on: false,
            unplugged: false,
            clock_us: 10_000,
            joystick: VecDeque::new(),
            joy_mask: 0,
            joy_seq: 0,
            to_host: VecDeque::new(),
            packets_from_host: Vec::new(),
            reassembler: Reassembler::default(),
            passthrough: false,
            boot: Default::default(),
            drop_every: None,
            copy_fails: None,
            blocks_seen: 0,
            build_tag: 0xC0FF_EE00,
            in_bootloader: false,
            flashed: Vec::new(),
            busy_writes: 0,
        }
    }
}

impl FakeMaster {
    fn send(&mut self, kind: u8, txn: u8, msg: &[u8]) {
        self.to_host
            .extend(protocol::encode(kind, txn, msg, IN_PACKET));
    }

    fn out_packet(&self) -> usize {
        if self.high_speed {
            OUT_PACKET_MAX
        } else {
            OUT_PACKET_MIN
        }
    }

    /// Events only after the host's first command, as the master.
    fn event(&mut self, msg: &[u8]) {
        if self.host_seen {
            self.send(KIND_EVENT, 0, msg);
        }
    }

    fn device_info(&self, player: u8) -> Vec<u8> {
        let mut r = vec![cmd::DEVICE_INFO, self.protocol, self.high_speed as u8];
        r.extend((IN_PACKET as u16).to_le_bytes());
        r.extend((self.out_packet() as u16).to_le_bytes());
        r.extend([0, 1, 0]);
        r.extend(self.build_tag.to_le_bytes());
        r.extend([
            CONFIG_VERSION,
            player,
            self.was_reset as u8
                | (self.stream_on as u8) << 1
                | (self.unsaved as u8) << 3
                | (self.edges_on as u8) << 4,
        ]);
        r.extend(self.present.to_le_bytes());
        // The switch is on DR (8), last in chain order: terminated while it
        // answers, otherwise none is.
        r.extend(if self.present >> 8 & 1 != 0 {
            [0, 8]
        } else {
            [1, 0xFF]
        });
        r.extend(if self.high_speed { 125u16 } else { 1000 }.to_le_bytes());
        r
    }

    pub fn queue_stale_device_info(&mut self, txn: u8, player: u8) {
        let r = self.device_info(player);
        self.send(KIND_RESP, txn, &r);
    }

    pub fn stream(&mut self, panel: u8, raw: [u16; 4], tare: [u16; 4], mask: u8) {
        if !self.stream_on {
            return;
        }
        self.clock_us += 7000;
        let mut m = vec![STREAM_FSR, panel];
        m.extend(self.clock_us.to_le_bytes());
        for v in raw.into_iter().chain(tare) {
            m.extend(v.to_le_bytes());
        }
        m.push(mask);
        self.send(KIND_STREAM, 0, &m);
    }

    /// A press or release, stamped with the master's clock as it is now.
    #[allow(dead_code)]
    pub fn edge(&mut self, panel: u8, down: bool) {
        if !self.edges_on {
            return;
        }
        let mut m = vec![STREAM_EDGES, 0, panel | (down as u8) << 4];
        m.extend(self.clock_us.to_le_bytes());
        self.send(KIND_STREAM, 0, &m);
    }

    /// A change of the joystick report: panel `panel` pressed or released.
    #[allow(dead_code)]
    pub fn joystick_change(&mut self, panel: u8, down: bool) {
        if down {
            self.joy_mask |= 1 << panel;
        } else {
            self.joy_mask &= !(1 << panel);
        }
        self.joy_seq = self.joy_seq.wrapping_add(1);
        let [lo, hi] = self.joy_mask.to_le_bytes();
        self.joystick.push_back([1, lo, hi, self.joy_seq]);
    }

    pub fn presence(&mut self, panel: u8, present: bool) {
        self.present = if present {
            self.present | 1 << panel
        } else {
            self.present & !(1 << panel)
        };
        self.event(&[evt::PRESENCE, panel, present as u8]);
    }

    fn config_result(&mut self, panel: usize, state: u8) {
        let crc = PadConfig::from_bytes(&self.config).map_or(0, |c| c.panel_crc(panel));
        let mut e = vec![evt::CONFIG_RESULT, panel as u8, state];
        e.extend(crc.to_le_bytes());
        self.event(&e);
    }

    fn handle(&mut self, txn: u8, m: &[u8]) {
        let code = m[0];
        // Transaction 0 is for frames only; the master ignores anything else.
        if txn == 0 && code != cmd::LED_FRAME {
            return;
        }
        if !self.host_seen {
            self.host_seen = true;
            if self.was_reset {
                self.event(&[evt::CONFIG_RESET]);
            }
        }
        if self.silent {
            return;
        }
        let r: Vec<u8> = match code {
            cmd::DEVICE_INFO => self.device_info(self.player),
            cmd::GET_CONFIG => [&[code, CONFIG_VERSION][..], &self.config].concat(),
            cmd::SET_CONFIG | cmd::APPLY_CONFIG => return self.set_config(txn, code, &m[1..]),
            cmd::SAVE_CONFIG => {
                if self.unsaved || self.was_reset {
                    self.config_writes += 1;
                    self.unsaved = false;
                    self.was_reset = false;
                }
                vec![code, 0]
            }
            cmd::PAD_STATUS => {
                let mut r = vec![code];
                for i in 0..9 {
                    let on = self.present >> i & 1 != 0;
                    r.push(on as u8);
                    r.extend((if on { 40u16 } else { 0xFFFF }).to_le_bytes());
                    r.push(if on { 100 } else { 0 });
                    r.extend(0u16.to_le_bytes());
                    r.push(if on { 0 } else { 5 });
                    r.extend((if on { 0xE370_7C2Eu32 } else { 0 }).to_le_bytes());
                    r.push(if on { (i == 8) as u8 } else { 0xFF });
                }
                r
            }
            cmd::GET_GROUPS => [&[code, 1][..], &self.groups].concat(),
            cmd::SET_GROUPS if m.len() == 2 + GROUPS_LEN => {
                self.groups.copy_from_slice(&m[2..]);
                vec![code, 0]
            }
            cmd::STREAM => {
                self.stream_on = m[1] != 0;
                vec![code, (m[2] != 0) as u8]
            }
            cmd::EDGE_STREAM if m.len() == 2 => {
                self.edges_on = m[1] != 0;
                vec![code, 0]
            }
            cmd::RESET_CONFIG => {
                self.config = PadConfig::default().to_bytes();
                self.was_reset = false;
                self.unsaved = false;
                self.lights = Lights::default().to_bytes();
                self.lights_unsaved = false;
                self.underglow = None;
                vec![code, 0]
            }
            cmd::GET_LIGHTS => {
                let flags = self.underglow.is_some() as u8 | (self.lights_unsaved as u8) << 1;
                [&[code, LIGHTS_VERSION][..], &self.lights, &[flags]].concat()
            }
            cmd::APPLY_LIGHTS if m.len() == 2 + LIGHTS_LEN => match Lights::from_bytes(&m[2..]) {
                Some(new) => {
                    let new = new.to_bytes();
                    if new[10..13] != self.lights[10..13] {
                        self.underglow = None;
                    }
                    self.lights_unsaved |= new != self.lights;
                    self.lights = new;
                    vec![code, 0]
                }
                None => vec![code, 2],
            },
            cmd::SAVE_LIGHTS => {
                self.lights_writes += self.lights_unsaved as usize;
                self.lights_unsaved = false;
                vec![code, 0]
            }
            cmd::UNDERGLOW if m.len() == 1 + 3 * UNDERGLOW_GROUPS || m.len() == 1 => {
                self.underglow = (m.len() > 1).then(|| m[1..].to_vec());
                vec![code, 0]
            }
            cmd::LED_FRAME if m.len() == 1 + 675 => {
                self.led_frames += 1;
                vec![code, 0]
            }
            cmd::LED_FRAME => vec![RESP_ERROR, code, 2],
            cmd::LED_MODE | cmd::ZERO_COUNTERS => vec![code, 0],
            cmd::SELF_TEST => {
                let mut r = vec![code, 0, 0, 0, 0xFF, 0x01];
                for s in 0..9u8 {
                    r.extend([s, 1]);
                }
                r
            }
            cmd::CLOCK_PROBE => {
                let mut r = vec![code];
                r.extend(&m[1..9]);
                r.extend(self.clock_us.to_le_bytes());
                r.extend((self.clock_us + 12).to_le_bytes());
                r
            }
            cmd::PASSTHROUGH => {
                self.passthrough = m[1] != 0;
                vec![code, 0]
            }
            cmd::BUS_FRAME if !self.passthrough => vec![RESP_ERROR, code, 3],
            cmd::BUS_FRAME => {
                self.bus_frame(m[1], m[2], &m[3..]);
                vec![code, 0]
            }
            cmd::REBOOT_BOOTLOADER if m[1..] == *protocol::REBOOT_MAGIC => {
                self.in_bootloader = true;
                vec![code, 0]
            }
            _ => vec![RESP_ERROR, code, 1],
        };
        if txn != 0 {
            self.send(KIND_RESP, txn, &r);
        }
    }

    /// What the answering panels' bootloaders do with one frame.
    fn bus_frame(&mut self, c: u8, addr: u8, p: &[u8]) {
        if c == b'D' {
            self.blocks_seen += 1;
            if self
                .drop_every
                .is_some_and(|n| self.blocks_seen.is_multiple_of(n))
            {
                return;
            }
        }
        for i in 0..9u8 {
            if self.present >> i & 1 == 0 || (addr != 0xFF && addr != i) {
                continue;
            }
            let copy_fails = self.copy_fails == Some(i);
            let b = &mut self.boot[i as usize];
            if c == b'B' {
                b.held = true;
                continue;
            }
            if !b.held {
                continue;
            }
            match c {
                b'Q' if addr == i => {
                    let missing: Vec<u16> = (0..b.blocks.len())
                        .filter(|&n| b.blocks[n].is_none())
                        .map(|n| n as u16)
                        .collect();
                    let mut e = vec![evt::BUS_FRAME, b'q', i, b.state, 1];
                    e.extend((missing.len() as u16).to_le_bytes());
                    for v in [b.app_len, b.app_crc, 0xC523_4B1B] {
                        e.extend(v.to_le_bytes());
                    }
                    for n in missing.iter().take(16) {
                        e.extend(n.to_le_bytes());
                    }
                    self.event(&e);
                }
                b'U' => {
                    b.len = u32::from_le_bytes(p[0..4].try_into().unwrap());
                    b.crc = u32::from_le_bytes(p[4..8].try_into().unwrap());
                    b.blocks = vec![None; (b.len as usize).div_ceil(crate::update::BLOCK)];
                    b.state = 2;
                }
                b'D' if b.state == 2 => {
                    let n = u16::from_le_bytes([p[0], p[1]]) as usize;
                    b.blocks[n] = Some(p[2..].to_vec());
                    if b.blocks.iter().all(Option::is_some) {
                        let all: Vec<u8> = b.blocks.iter().flatten().flatten().copied().collect();
                        let good =
                            all.len() == b.len as usize && crate::update::crc32(&all) == b.crc;
                        b.state = if good { 3 } else { 4 };
                    }
                }
                b'A' if b.state == 3 && p == b.crc.to_le_bytes() => {
                    if copy_fails {
                        b.state = 7;
                    } else {
                        (b.state, b.app_len, b.app_crc) = (6, b.len, b.crc);
                    }
                }
                b'X' => {
                    b.held = false;
                    b.state = 0;
                    b.blocks.clear();
                }
                _ => {}
            }
        }
    }

    /// Set config, or Apply config, which saves nothing and tells only the
    /// panels whose values changed.
    fn set_config(&mut self, txn: u8, code: u8, a: &[u8]) {
        if a.first() != Some(&CONFIG_VERSION) {
            return self.send(KIND_RESP, txn, &[code, 1]);
        }
        if a.len() != 1 + BLOCK_LEN {
            return self.send(KIND_RESP, txn, &[RESP_ERROR, code, 2]);
        }
        let Some(new) = PadConfig::from_bytes(&a[1..]).filter(|c| c.settings.is_valid()) else {
            return self.send(KIND_RESP, txn, &[code, 2, 0xFF, 0xFF]);
        };
        if let Some((p, ch)) = new.first_invalid() {
            return self.send(KIND_RESP, txn, &[code, 2, p as u8, ch as u8]);
        }
        let apply = code == cmd::APPLY_CONFIG;
        // What one panel is sent: its channels and the pad's settings.
        let panel = |block: &[u8], p: usize| {
            let at = SET_LEN + p * PANEL_LEN;
            [&block[at..at + PANEL_LEN], &block[..SET_LEN]].concat()
        };
        // As the master: answering panels drop to waiting, then the response,
        // then each panel confirms once its push comes round.
        let owed: Vec<usize> = (0..9)
            .filter(|&p| self.present >> p & 1 != 0)
            .filter(|&p| !apply || panel(&self.config, p) != panel(&a[1..], p))
            .collect();
        if apply {
            self.config_applies += 1;
            self.unsaved |= self.config[..] != a[1..];
        } else {
            self.config_writes += 1;
            self.unsaved = false;
            self.was_reset = false;
        }
        self.config.copy_from_slice(&a[1..]);
        for &p in &owed {
            self.config_result(p, 1);
        }
        self.send(KIND_RESP, txn, &[code, 0]);
        for &p in &owed {
            self.config_result(p, 0);
        }
    }
}

type Plugged = Vec<(String, Arc<Mutex<FakeMaster>>)>;

/// The USB bus: masters plugged in by path.
#[derive(Clone, Default)]
pub(crate) struct FakeBus {
    masters: Arc<Mutex<Plugged>>,
}

impl FakeBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn plug(&self, path: &str, master: FakeMaster) {
        let mut ms = self.masters.lock().unwrap();
        ms.retain(|(p, _)| p != path);
        ms.push((path.to_owned(), Arc::new(Mutex::new(master))));
    }

    pub fn unplug(&self, path: &str) {
        let mut ms = self.masters.lock().unwrap();
        if let Some(i) = ms.iter().position(|(p, _)| p == path) {
            ms.remove(i).1.lock().unwrap().unplugged = true;
        }
    }

    pub fn with<R>(&self, path: &str, f: impl FnOnce(&mut FakeMaster) -> R) -> R {
        let m = self
            .masters
            .lock()
            .unwrap()
            .iter()
            .find(|(p, _)| p == path)
            .expect("plugged in")
            .1
            .clone();
        let mut m = m.lock().unwrap();
        f(&mut m)
    }

    pub fn opener(&self) -> FakeOpener {
        FakeOpener { bus: self.clone() }
    }
}

pub(crate) struct FakeOpener {
    bus: FakeBus,
}

impl Opener for FakeOpener {
    fn scan(&mut self) -> Vec<String> {
        self.bus
            .masters
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, m)| !m.lock().unwrap().in_bootloader)
            .map(|(p, _)| p.clone())
            .collect()
    }

    fn bootloaders(&mut self) -> Vec<String> {
        self.bus
            .masters
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, m)| m.lock().unwrap().in_bootloader)
            .map(|(p, _)| p.clone())
            .collect()
    }

    fn open_bootloader(&mut self, path: &str) -> Result<Box<dyn Bootloader>> {
        Ok(Box::new(FakeHalfKay {
            bus: self.bus.clone(),
            path: path.to_owned(),
        }))
    }

    fn open_joystick(&mut self, path: &str) -> Result<Box<dyn InputLink>> {
        let ms = self.bus.masters.lock().unwrap();
        let m = ms
            .iter()
            .find(|(p, _)| p == path)
            .ok_or(Error::Hid("no such path".into()))?
            .1
            .clone();
        Ok(Box::new(FakeInput { master: m }))
    }

    fn open(&mut self, path: &str) -> Result<(Box<dyn Link>, Box<dyn Link>)> {
        let ms = self.bus.masters.lock().unwrap();
        let m = ms
            .iter()
            .find(|(p, _)| p == path)
            .ok_or(Error::Hid("no such path".into()))?
            .1
            .clone();
        Ok((
            Box::new(FakeLink {
                master: m.clone(),
                reads: true,
            }),
            Box::new(FakeLink {
                master: m,
                reads: false,
            }),
        ))
    }
}

struct FakeInput {
    master: Arc<Mutex<FakeMaster>>,
}

impl InputLink for FakeInput {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<Option<InputReport>> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            {
                let mut m = self.master.lock().unwrap();
                if m.unplugged {
                    return Err(Error::Hid("unplugged".into()));
                }
                if let Some(r) = m.joystick.pop_front() {
                    buf[..4].copy_from_slice(&r);
                    return Ok(Some(InputReport { len: 4, at: None }));
                }
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_micros(200));
        }
    }
}

struct FakeLink {
    master: Arc<Mutex<FakeMaster>>,
    reads: bool,
}

impl Link for FakeLink {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            {
                let mut m = self.master.lock().unwrap();
                if m.unplugged || (m.in_bootloader && m.to_host.is_empty()) {
                    return Err(Error::Hid("unplugged".into()));
                }
                if self.reads
                    && let Some(p) = m.to_host.pop_front()
                {
                    buf[..IN_PACKET].copy_from_slice(&p);
                    return Ok(IN_PACKET);
                }
            }
            if Instant::now() >= deadline {
                return Ok(0);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn write(&mut self, packet: &[u8]) -> Result<()> {
        let mut m = self.master.lock().unwrap();
        if m.unplugged {
            return Err(Error::Hid("unplugged".into()));
        }
        m.packets_from_host.push(packet.len());
        if let Feed::Complete(msg) = m.reassembler.feed(packet)
            && msg.kind == KIND_CMD
            && !msg.data.is_empty()
        {
            m.handle(msg.txn, &msg.data);
        }
        Ok(())
    }

    fn out_packet(&self) -> usize {
        self.master.lock().unwrap().out_packet()
    }
}

struct FakeHalfKay {
    bus: FakeBus,
    path: String,
}

impl Bootloader for FakeHalfKay {
    fn write(&mut self, packet: &[u8]) -> Result<()> {
        assert_eq!(packet.len(), crate::master_update::PACKET);
        let next = self.bus.with(&self.path, |m| {
            if m.busy_writes > 0 {
                m.busy_writes -= 1;
                return Err(Error::Hid("busy".into()));
            }
            if packet[..3] != [0xFF; 3] {
                m.flashed.push(packet.to_vec());
                return Ok(None);
            }
            // The jump: the new program starts, with the old EEPROM.
            m.unplugged = true;
            Ok(Some(FakeMaster {
                player: m.player,
                present: m.present,
                high_speed: m.high_speed,
                config: m.config,
                groups: m.groups,
                lights: m.lights,
                build_tag: 0x0DDB_A115,
                flashed: std::mem::take(&mut m.flashed),
                ..Default::default()
            }))
        })?;
        if let Some(master) = next {
            self.bus.plug(&self.path, master);
        }
        Ok(())
    }
}
