use core::{num::NonZeroU32, time::Duration};

use crate::{monotonic::ticks_to_duration, rtc::RtcTime, unix};

/// A point in wall-clock time
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeStamp(Duration);

impl TimeStamp {
    /// Whole seconds since the Unix epoch.
    pub fn unix_secs(self) -> u64 {
        self.0.as_secs()
    }

    /// Milliseconds since the Unix epoch.
    pub fn unix_millis(self) -> u128 {
        self.0.as_millis()
    }

    /// Nanoseconds since the Unix epoch.
    pub fn unix_nanos(self) -> u128 {
        self.0.as_nanos()
    }

    /// `None` if `earlier` is later than `self`.
    pub fn checked_duration_since(self, earlier: Self) -> Option<Duration> {
        self.0.checked_sub(earlier.0)
    }
}

impl RtcTime {
    pub(crate) fn to_timestamp(self) -> TimeStamp {
        TimeStamp(Duration::from_secs(unix::to_unix_time(self)))
    }
}

/// Pairs a wall-clock time with the tick count at which it was true.
pub(crate) struct Anchor {
    wall: TimeStamp,
    ticks: u64,
}

impl Anchor {
    pub(crate) fn new(wall: TimeStamp, ticks: u64) -> Self {
        Self { wall, ticks }
    }

    pub(crate) fn now(&self, ticks: u64, hz: NonZeroU32) -> TimeStamp {
        let elapsed = ticks_to_duration(ticks.saturating_sub(self.ticks), hz);
        TimeStamp(self.wall.0.saturating_add(elapsed))
    }

    pub(crate) fn resync(&mut self, rtc: TimeStamp, ticks: u64, hz: NonZeroU32) {
        let last = TimeStamp(rtc.0 + Duration::new(0, 999_999_999));
        let corrected = self.now(ticks, hz).clamp(rtc, last);
        *self = Self::new(corrected, ticks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: NonZeroU32 = NonZeroU32::new(1000).unwrap();

    fn at(millis: u64) -> TimeStamp {
        TimeStamp(Duration::from_millis(millis))
    }

    #[test]
    fn advances_with_ticks() {
        let anchor = Anchor::new(at(10_000), 500);
        assert_eq!(anchor.now(500, HZ), at(10_000));
        assert_eq!(anchor.now(2_000, HZ), at(11_500));
    }

    #[test]
    fn resync_keeps_a_clock_that_agrees() {
        let mut anchor = Anchor::new(at(10_000), 0);
        anchor.resync(at(12_000), 2_700, HZ);
        assert_eq!(anchor.now(2_700, HZ), at(12_700));
    }

    #[test]
    fn resync_corrects_a_slow_clock() {
        let mut anchor = Anchor::new(at(10_000), 0);
        anchor.resync(at(15_000), 2_000, HZ);
        assert_eq!(anchor.now(2_000, HZ), at(15_000));
    }

    #[test]
    fn resync_corrects_a_fast_clock() {
        let mut anchor = Anchor::new(at(10_000), 0);
        anchor.resync(at(11_000), 5_000, HZ);
        assert_eq!(anchor.now(5_000, HZ).unix_nanos(), 11_999_999_999);
    }
}
