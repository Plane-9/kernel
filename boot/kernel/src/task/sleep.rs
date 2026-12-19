use core::time::Duration;

use sched::Sleepers;
use spin::Mutex;
use x86_64::instructions::interrupts;

/// Only locked with interrupts off.
static SLEEPERS: Mutex<Sleepers> = Mutex::new(Sleepers::new());

pub fn sleep(duration: Duration) {
    if duration.is_zero() {
        return;
    }

    // One extra tick, because the current one is already partly over.
    let ticks = time::duration_to_ticks(duration).saturating_add(1);
    sleep_until(time::ticks().saturating_add(ticks));
}

pub fn sleep_until(deadline: u64) {
    let enabled = interrupts::are_enabled();
    interrupts::disable();
    // Loops because a task can be woken early by a stale entry or another queue.
    while time::ticks() < deadline && !super::interrupted() {
        SLEEPERS.lock().add(deadline, super::current());
        super::block();
    }
    if enabled {
        interrupts::enable();
    }
}

/// Wakes `id` once `deadline` passes, if it is blocked then. Call with interrupts off.
pub fn wake_at(deadline: u64, id: u64) {
    SLEEPERS.lock().add(deadline, id);
}

pub fn wake_expired() {
    let Some(mut sleepers) = SLEEPERS.try_lock() else {
        return;
    };
    let now = time::ticks();
    while let Some(id) = sleepers.pop_expired(now) {
        super::wake(id);
    }
}
