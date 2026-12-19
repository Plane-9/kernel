// SPDX-License-Identifier: MPL-2.0

//! Futexes: tasks wait on a word of their memory until another task wakes that word.

use alloc::collections::{BTreeMap, VecDeque};

use spin::Mutex;
use x86_64::instructions::interrupts;

/// A word: the address space it is in, by its top page table, and its address there.
pub type Key = (u64, u64);

#[derive(Debug, PartialEq, Eq)]
pub enum WaitError {
    /// The word no longer held the expected value.
    Changed,
    TimedOut,
    /// Killed, or a note waits to be run.
    Interrupted,
}

/// Only locked with interrupts off.
static WAITERS: Mutex<BTreeMap<Key, VecDeque<u64>>> = Mutex::new(BTreeMap::new());

/// Blocks until `wake` on `key`, if `holds` still says the word has the expected value.
/// May also return early for no reason, as any futex can: callers check the word again.
pub fn wait(
    key: Key,
    holds: impl FnOnce() -> bool,
    deadline: Option<u64>,
) -> Result<(), WaitError> {
    let enabled = interrupts::are_enabled();
    interrupts::disable();
    let result = wait_with_interrupts_off(key, holds, deadline);
    if enabled {
        interrupts::enable();
    }
    result
}

fn wait_with_interrupts_off(
    key: Key,
    holds: impl FnOnce() -> bool,
    deadline: Option<u64>,
) -> Result<(), WaitError> {
    if super::interrupted() {
        return Err(WaitError::Interrupted);
    }
    let me = super::current();
    {
        let mut waiters = WAITERS.lock();
        if !holds() {
            return Err(WaitError::Changed);
        }
        waiters.entry(key).or_default().push_back(me);
    }
    if let Some(deadline) = deadline {
        super::sleep::wake_at(deadline, me);
    }
    super::block();

    if !forget(key, me) {
        Ok(())
    } else if super::interrupted() {
        Err(WaitError::Interrupted)
    } else if deadline.is_some_and(|deadline| time::ticks() >= deadline) {
        Err(WaitError::TimedOut)
    } else {
        Ok(())
    }
}

/// Takes `id` off `key`'s queue; false if a `wake` already did.
fn forget(key: Key, id: u64) -> bool {
    let mut waiters = WAITERS.lock();
    let Some(queue) = waiters.get_mut(&key) else {
        return false;
    };
    let found = queue.iter().position(|&waiter| waiter == id);
    if let Some(at) = found {
        queue.remove(at);
    }
    if queue.is_empty() {
        waiters.remove(&key);
    }
    found.is_some()
}

/// Wakes up to `count` tasks waiting on `key`, oldest first, and returns how many.
pub fn wake(key: Key, count: usize) -> usize {
    interrupts::without_interrupts(|| {
        let mut waiters = WAITERS.lock();
        let Some(queue) = waiters.get_mut(&key) else {
            return 0;
        };
        let mut woken = 0;
        while woken < count
            && let Some(id) = queue.pop_front()
        {
            super::wake(id);
            woken += 1;
        }
        if queue.is_empty() {
            waiters.remove(&key);
        }
        woken
    })
}
