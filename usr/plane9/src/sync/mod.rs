//! Locks that put waiting threads to sleep, built on futexes.

mod mutex;
mod rwlock;

pub use mutex::{Mutex, MutexGuard};
pub use rwlock::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use core::{sync::atomic::AtomicU32, time::Duration};

use abi::futex_ops;

use crate::{
    error::{Error, Result},
    raw,
};

/// Sleeps while `word` holds `expected`, for at most `timeout`. It may return early,
/// so check the word again. `Err(ETIMEDOUT)` once the timeout passed.
pub fn futex_wait(word: &AtomicU32, expected: u32, timeout: Option<Duration>) -> Result<()> {
    let timeout = timeout.map_or(u64::MAX, |t| t.as_nanos().min(u64::MAX as u128 - 1) as u64);
    match raw::futex(word, futex_ops::WAIT, expected, timeout) {
        Err(Error::EAGAIN) => Ok(()),
        result => result.map(|_| ()),
    }
}

/// Wakes up to `count` threads waiting on `word` and returns how many.
pub fn futex_wake(word: &AtomicU32, count: u32) -> usize {
    raw::futex(word, futex_ops::WAKE, count, 0).unwrap_or(0) as usize
}
