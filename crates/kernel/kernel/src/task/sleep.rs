// SPDX-License-Identifier: MPL-2.0

//! Timed sleeps: tasks park until a tick deadline, and the timer IRQ wakes them.

use alloc::collections::BinaryHeap;
use core::cmp::Reverse;

use spin::Mutex;
use x86_64::instructions::interrupts;

use crate::time;

/// (deadline, task id), earliest first. Only locked with interrupts off.
static SLEEPERS: Mutex<BinaryHeap<Reverse<(u64, u64)>>> = Mutex::new(BinaryHeap::new());

/// Blocks the current task for at least `ticks` ticks.
pub fn sleep(ticks: u64) {
    sleep_until(time::ticks().saturating_add(ticks))
}

/// Blocks the current task until `time::ticks()` reaches `deadline`.
pub fn sleep_until(deadline: u64) {
    let enabled = interrupts::are_enabled();
    interrupts::disable();
    // Loops because a task can be woken early by a stale entry or another queue.
    while time::ticks() < deadline {
        SLEEPERS.lock().push(Reverse((deadline, super::current())));
        super::block();
    }
    if enabled {
        interrupts::enable();
    }
}

/// Wakes every task whose deadline has passed. Called by the timer IRQ; never allocates.
pub fn wake_expired() {
    let Some(mut sleepers) = SLEEPERS.try_lock() else {
        return;
    };
    let now = time::ticks();
    while let Some(&Reverse((deadline, id))) = sleepers.peek() {
        if deadline > now {
            break;
        }
        sleepers.pop();
        super::wake(id);
    }
}
