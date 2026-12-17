//! The one host clock the audio and the pad's reports are both timed on.
//!
//! On macOS it is `mach_absolute_time` in nanoseconds: CoreAudio stamps each
//! callback with it and IOKit each HID report, so nothing has to be converted
//! between clocks or calibrated against `Instant`. On Linux it is
//! `CLOCK_MONOTONIC`, for ALSA and evdev alike.

/// A `mach_absolute_time` value in nanoseconds.
#[cfg(target_os = "macos")]
pub fn from_mach(ticks: u64) -> u64 {
    use std::sync::OnceLock;
    static RATIO: OnceLock<(u32, u32)> = OnceLock::new();
    let (numer, denom) = *RATIO.get_or_init(|| {
        let mut info = mach2::mach_time::mach_timebase_info_data_t { numer: 0, denom: 0 };
        // SAFETY: writes into the local and keeps no pointer.
        let status = unsafe { mach2::mach_time::mach_timebase_info(&mut info) };
        assert!(
            status == 0 && info.denom != 0,
            "mach_timebase_info failed ({status})"
        );
        (info.numer, info.denom)
    });
    (u128::from(ticks) * u128::from(numer) / u128::from(denom)) as u64
}

/// Now, in nanoseconds on the host clock.
#[cfg(target_os = "macos")]
pub fn now() -> u64 {
    // SAFETY: reads the monotonic clock; takes nothing.
    from_mach(unsafe { mach2::mach_time::mach_absolute_time() })
}

/// Now, in nanoseconds on `CLOCK_MONOTONIC`, which ALSA and evdev stamp with.
#[cfg(target_os = "linux")]
pub fn now() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: writes into the local and keeps no pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn now() -> u64 {
    use std::sync::LazyLock;
    use std::time::Instant;
    static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
    EPOCH.elapsed().as_nanos() as u64
}
