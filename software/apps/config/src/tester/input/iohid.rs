//! Reads the pads' joystick reports through IOKit, after DeadSync's
//! `deadlib-input-native/src/backend/iohid.rs` (GPL-3.0, commit `bacdc3e37`).
//!
//! As there, events are timed by the kernel, not by when this process reads
//! them. Different: it takes whole reports rather than changed values, so the
//! sequence number and the pad's 10 ms repeats are seen, and it matches only
//! the pad, so macOS doesn't ask to monitor the keyboard.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::null;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use super::{Event, Report, decode};
use crate::tester::clock;

const VID: i32 = 0x16C0;
const PID: i32 = 0x0487;
/// Generic desktop, joystick: not the vendor interface the SDK opens.
const USAGE_PAGE: i32 = 1;
const USAGE: i32 = 4;

type CfRef = *const c_void;
type Manager = *mut c_void;
type Device = *mut c_void;
type DeviceCallback = extern "C" fn(*mut c_void, i32, *mut c_void, Device);
type ReportCallback = extern "C" fn(*mut c_void, i32, *mut c_void, u32, u32, *const u8, isize, u64);

const UTF8: u32 = 0x0800_0100;
const NUMBER_SINT32: isize = 3;

#[repr(C)]
struct CallBacks {
    _opaque: [u8; 0],
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: CfRef;
    static kCFTypeDictionaryKeyCallBacks: CallBacks;
    static kCFTypeDictionaryValueCallBacks: CallBacks;
    fn CFRunLoopGetCurrent() -> CfRef;
    fn CFRunLoopRunInMode(mode: CfRef, seconds: f64, after_one_source: u8) -> i32;
    fn CFStringCreateWithCString(alloc: CfRef, string: *const c_char, encoding: u32) -> CfRef;
    fn CFStringGetCString(string: CfRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFStringGetTypeID() -> usize;
    fn CFGetTypeID(cf: CfRef) -> usize;
    fn CFNumberCreate(alloc: CfRef, kind: isize, value: *const c_void) -> CfRef;
    fn CFDictionaryCreate(
        alloc: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: isize,
        key_callbacks: *const CallBacks,
        value_callbacks: *const CallBacks,
    ) -> CfRef;
    fn CFRelease(cf: CfRef);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDManagerCreate(alloc: CfRef, options: u32) -> Manager;
    fn IOHIDManagerSetDeviceMatching(manager: Manager, matching: CfRef);
    fn IOHIDManagerRegisterDeviceMatchingCallback(
        manager: Manager,
        callback: DeviceCallback,
        context: *mut c_void,
    );
    fn IOHIDManagerRegisterDeviceRemovalCallback(
        manager: Manager,
        callback: DeviceCallback,
        context: *mut c_void,
    );
    fn IOHIDManagerRegisterInputReportWithTimeStampCallback(
        manager: Manager,
        callback: ReportCallback,
        context: *mut c_void,
    );
    fn IOHIDManagerScheduleWithRunLoop(manager: Manager, run_loop: CfRef, mode: CfRef);
    fn IOHIDManagerUnscheduleFromRunLoop(manager: Manager, run_loop: CfRef, mode: CfRef);
    fn IOHIDManagerOpen(manager: Manager, options: u32) -> i32;
    fn IOHIDManagerClose(manager: Manager, options: u32) -> i32;
    fn IOHIDDeviceGetProperty(device: Device, key: CfRef) -> CfRef;
}

/// The reading thread. Dropping it stops it.
pub struct Reader {
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    pub fn start() -> Result<Self, String> {
        let (tx, events) = channel();
        let (ready_tx, ready) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("pad-input".into())
            .spawn(move || run(tx, &ready_tx, &stopped))
            .map_err(|e| format!("can't start the input thread: {e}"))?;
        ready
            .recv()
            .map_err(|_| "the input thread stopped".to_string())??;
        Ok(Self {
            events,
            stop,
            thread: Some(thread),
        })
    }

    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the callbacks work on. Only the input thread touches it.
struct State {
    tx: Sender<Event>,
    serials: HashMap<usize, Arc<str>>,
    serial_key: CfRef,
}

/// A CFString that lives for the process.
fn string(text: &CStr) -> CfRef {
    // SAFETY: the text is NUL-terminated and copied.
    unsafe { CFStringCreateWithCString(null(), text.as_ptr(), UTF8) }
}

/// The matching dictionary for a pad's joystick interface.
fn matching() -> CfRef {
    let pairs = [
        (c"VendorID", VID),
        (c"ProductID", PID),
        (c"PrimaryUsagePage", USAGE_PAGE),
        (c"PrimaryUsage", USAGE),
    ];
    let keys = pairs.map(|(key, _)| string(key));
    // SAFETY: each number is read from a live i32. The dictionary retains the
    // keys and values, so ours are released.
    unsafe {
        let values =
            pairs.map(|(_, v)| CFNumberCreate(null(), NUMBER_SINT32, (&raw const v).cast()));
        let dictionary = CFDictionaryCreate(
            null(),
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as isize,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        keys.into_iter().chain(values).for_each(|cf| CFRelease(cf));
        dictionary
    }
}

fn serial(state: &State, device: Device) -> Arc<str> {
    let mut buffer = [0 as c_char; 64];
    // SAFETY: the device is live in its callback; the property is borrowed,
    // checked to be a string, and copied into the buffer with its NUL.
    unsafe {
        let value = IOHIDDeviceGetProperty(device, state.serial_key);
        if !value.is_null()
            && CFGetTypeID(value) == CFStringGetTypeID()
            && CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0
        {
            return CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into();
        }
    }
    "unknown".into()
}

extern "C" fn on_match(context: *mut c_void, _: i32, _: *mut c_void, device: Device) {
    // SAFETY: `context` is the State `run` owns, used only on its thread.
    let state = unsafe { &mut *context.cast::<State>() };
    let serial = serial(state, device);
    state.serials.insert(device as usize, Arc::clone(&serial));
    let _ = state.tx.send(Event::Connected(serial));
}

extern "C" fn on_remove(context: *mut c_void, _: i32, _: *mut c_void, device: Device) {
    // SAFETY: as in `on_match`.
    let state = unsafe { &mut *context.cast::<State>() };
    if let Some(serial) = state.serials.remove(&(device as usize)) {
        let _ = state.tx.send(Event::Disconnected(serial));
    }
}

extern "C" fn on_report(
    context: *mut c_void,
    result: i32,
    sender: *mut c_void,
    _kind: u32,
    _id: u32,
    report: *const u8,
    length: isize,
    timestamp: u64,
) {
    let received = clock::now();
    if result != 0 || report.is_null() || length <= 0 {
        return;
    }
    // SAFETY: as in `on_match`; IOKit gives `length` bytes for this call.
    let (state, bytes) = unsafe {
        (
            &mut *context.cast::<State>(),
            std::slice::from_raw_parts(report, length as usize),
        )
    };
    let (Some(serial), Some((mask, seq))) = (state.serials.get(&(sender as usize)), decode(bytes))
    else {
        return;
    };
    let _ = state.tx.send(Event::Report(Report {
        serial: Arc::clone(serial),
        at: clock::from_mach(timestamp),
        received,
        mask,
        seq,
    }));
}

fn run(tx: Sender<Event>, ready: &Sender<Result<(), String>>, stop: &AtomicBool) {
    let mut state = Box::new(State {
        tx,
        serials: HashMap::new(),
        serial_key: string(c"SerialNumber"),
    });
    let context: *mut c_void = (&raw mut *state).cast();
    // SAFETY: the manager is scheduled on this thread's run loop, so the
    // callbacks run only inside CFRunLoopRunInMode below, while `state` lives;
    // it is closed and released before `state` is dropped.
    unsafe {
        let manager = IOHIDManagerCreate(null(), 0);
        if manager.is_null() {
            let _ = ready.send(Err("can't create the HID manager".into()));
            return;
        }
        let dictionary = matching();
        IOHIDManagerSetDeviceMatching(manager, dictionary);
        CFRelease(dictionary);
        IOHIDManagerRegisterDeviceMatchingCallback(manager, on_match, context);
        IOHIDManagerRegisterDeviceRemovalCallback(manager, on_remove, context);
        IOHIDManagerRegisterInputReportWithTimeStampCallback(manager, on_report, context);
        let run_loop = CFRunLoopGetCurrent();
        IOHIDManagerScheduleWithRunLoop(manager, run_loop, kCFRunLoopDefaultMode);
        // Shared, not seized: games and the SDK still see the pad.
        let status = IOHIDManagerOpen(manager, 0);
        let _ = ready.send(if status == 0 {
            Ok(())
        } else {
            Err(format!("can't open the pad (IOKit {status:#x})"))
        });
        while status == 0 && !stop.load(Ordering::Relaxed) {
            // The wait only bounds how soon `stop` is seen; reports are
            // delivered as they arrive.
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, 0);
        }
        IOHIDManagerUnscheduleFromRunLoop(manager, run_loop, kCFRunLoopDefaultMode);
        IOHIDManagerClose(manager, 0);
        CFRelease(manager.cast_const());
        CFRelease(state.serial_key);
    }
}
