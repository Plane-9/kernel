//! Kernel timekeeping
//!
//! Assumes UTC.

#![cfg_attr(not(test), no_std)]

mod clock;
mod monotonic;
mod rtc;
mod unix;

use core::{num::NonZeroU32, time::Duration};

use spin::{Mutex, Once};
use x86_64::instructions::interrupts::without_interrupts;

pub use clock::TimeStamp;
pub use rtc::RtcError;

static TICKS: monotonic::TickCounter = monotonic::TickCounter::new();
static SYSTEM: Once<System> = Once::new();

struct System {
    hz: NonZeroU32,
    boot_time: TimeStamp,
    anchor: Mutex<clock::Anchor>,
    rtc: Mutex<rtc::Rtc>,
}

fn system() -> &'static System {
    SYSTEM.get().expect("time::init has not been called")
}

/// Reads the RTC and starts the wall clock.
///
/// `hz` is the rate at which the timer interrupt calls [`tick`].
pub fn init(hz: NonZeroU32) -> Result<(), RtcError> {
    SYSTEM
        .try_call_once(|| {
            // SAFETY: this crate assumes it is the only user of the CMOS ports.
            let mut rtc = unsafe { rtc::Rtc::new() };
            let now = rtc.read()?.to_timestamp();

            Ok(System {
                hz,
                boot_time: now,
                anchor: Mutex::new(clock::Anchor::new(now, TICKS.get())),
                rtc: Mutex::new(rtc),
            })
        })
        .map(|_| ())
}

pub fn tick() {
    TICKS.increment();
}

pub fn ticks() -> u64 {
    TICKS.get()
}

pub fn duration_to_ticks(duration: Duration) -> u64 {
    let hz = u128::from(system().hz.get());
    let ticks = (duration.as_nanos() * hz).div_ceil(1_000_000_000);
    u64::try_from(ticks).unwrap_or(u64::MAX)
}

/// Time counted by the timer since it started.
///
/// Panics if [`init`] has not succeeded.
pub fn uptime() -> Duration {
    monotonic::ticks_to_duration(TICKS.get(), system().hz)
}

/// The current wall-clock time. May step when [`sync`] corrects drift.
///
/// Panics if [`init`] has not succeeded.
pub fn stamp() -> TimeStamp {
    let system = system();
    without_interrupts(|| system.anchor.lock().now(TICKS.get(), system.hz))
}

/// Wall-clock time at `init`.
///
/// Panics if [`init`] has not succeeded.
pub fn boot_time() -> TimeStamp {
    system().boot_time
}

/// Corrects the wall clock against the RTC.
///
/// Panics if [`init`] has not succeeded.
pub fn sync() -> Result<(), RtcError> {
    let system = system();
    let mut rtc = system.rtc.try_lock().ok_or(RtcError::Busy)?;
    // Interrupts stay enabled here: the read can take milliseconds.
    let now = rtc.read()?.to_timestamp();

    without_interrupts(|| {
        system.anchor.lock().resync(now, TICKS.get(), system.hz);
    });
    Ok(())
}
