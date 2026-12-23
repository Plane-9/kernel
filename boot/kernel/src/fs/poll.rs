//! Waiting for any of several files. Pipes and provider channels say when they change;
//! everything else is asked again after its provider's period.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::task::{self, Interrupted, WaitQueue};

static CHANGES: AtomicU64 = AtomicU64::new(0);
static POLLERS: WaitQueue = WaitQueue::new();

/// Call after something a file's readiness depends on changed.
pub fn notify() {
    CHANGES.fetch_add(1, Ordering::SeqCst);
    POLLERS.wake_all();
}

/// Read before checking the files, to pass to `wait`.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::SeqCst)
}

/// Blocks until a `notify` after `seen`, or `deadline` in ticks.
pub fn wait(seen: u64, deadline: Option<u64>) -> Result<(), Interrupted> {
    let me = task::current();
    POLLERS.wait_until(|| {
        // A wake by the deadline leaves the task queued.
        POLLERS.forget(me);
        if changes() != seen || deadline.is_some_and(|deadline| time::ticks() >= deadline) {
            return Some(());
        }
        if let Some(deadline) = deadline {
            task::wake_at(deadline, me);
        }
        None
    })
}
