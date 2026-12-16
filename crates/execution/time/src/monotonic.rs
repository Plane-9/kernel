use core::{
    num::NonZeroU32,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

/// Ticks since the timer started. Never reset.
pub struct TickCounter(AtomicU64);

impl TickCounter {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub fn increment(&self) {
        // The counter publishes no other data, so Relaxed is enough.
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Exact to the nanosecond (rounded down), with no intermediate overflow.
pub fn ticks_to_duration(ticks: u64, hz: NonZeroU32) -> Duration {
    let hz = u64::from(hz.get());
    // The remainder is below 2^32, so the product fits in a u64.
    let nanos = ticks % hz * 1_000_000_000 / hz;
    Duration::new(ticks / hz, nanos as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).unwrap()
    }

    #[test]
    fn converts_ticks() {
        assert_eq!(
            ticks_to_duration(1500, hz(1000)),
            Duration::from_millis(1500)
        );
        assert_eq!(
            ticks_to_duration(1, hz(3)),
            Duration::from_nanos(333_333_333)
        );
    }

    #[test]
    fn does_not_overflow() {
        assert_eq!(ticks_to_duration(u64::MAX, hz(1)).as_secs(), u64::MAX);
        ticks_to_duration(u64::MAX, hz(u32::MAX));
    }
}
