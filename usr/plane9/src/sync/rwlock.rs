use core::{
    cell::UnsafeCell,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicU32, Ordering},
};

use super::{futex_wait, futex_wake};

/// The state while a writer holds the lock; otherwise it counts the readers.
const WRITER: u32 = u32::MAX;

/// Many readers or one writer. Waiters sleep on `changed`, which every release bumps.
pub struct RwLock<T: ?Sized> {
    state: AtomicU32,
    changed: AtomicU32,
    sleepers: AtomicU32,
    data: UnsafeCell<T>,
}

unsafe impl<T: ?Sized + Send> Send for RwLock<T> {}
unsafe impl<T: ?Sized + Send + Sync> Sync for RwLock<T> {}

pub struct RwLockReadGuard<'a, T: ?Sized> {
    lock: &'a RwLock<T>,
}

pub struct RwLockWriteGuard<'a, T: ?Sized> {
    lock: &'a RwLock<T>,
}

unsafe impl<T: ?Sized + Sync> Sync for RwLockReadGuard<'_, T> {}
unsafe impl<T: ?Sized + Sync> Sync for RwLockWriteGuard<'_, T> {}

impl<T> RwLock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            state: AtomicU32::new(0),
            changed: AtomicU32::new(0),
            sleepers: AtomicU32::new(0),
            data: UnsafeCell::new(value),
        }
    }

    pub fn into_inner(self) -> T {
        self.data.into_inner()
    }
}

impl<T: ?Sized> RwLock<T> {
    pub fn read(&self) -> RwLockReadGuard<'_, T> {
        self.acquire(|state| (state < WRITER - 1).then(|| state + 1));
        RwLockReadGuard { lock: self }
    }

    pub fn write(&self) -> RwLockWriteGuard<'_, T> {
        self.acquire(|state| (state == 0).then_some(WRITER));
        RwLockWriteGuard { lock: self }
    }

    pub fn try_read(&self) -> Option<RwLockReadGuard<'_, T>> {
        self.try_acquire(|state| (state < WRITER - 1).then(|| state + 1))
            .then_some(RwLockReadGuard { lock: self })
    }

    pub fn try_write(&self) -> Option<RwLockWriteGuard<'_, T>> {
        self.try_acquire(|state| (state == 0).then_some(WRITER))
            .then_some(RwLockWriteGuard { lock: self })
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }

    fn try_acquire(&self, next: impl Fn(u32) -> Option<u32>) -> bool {
        self.state
            .try_update(Ordering::SeqCst, Ordering::SeqCst, next)
            .is_ok()
    }

    fn acquire(&self, next: impl Fn(u32) -> Option<u32>) {
        if self.try_acquire(&next) {
            return;
        }
        self.sleepers.fetch_add(1, Ordering::SeqCst);
        loop {
            // Read before checking the state: a release in between changes it, so we
            // do not sleep through that release.
            let seen = self.changed.load(Ordering::SeqCst);
            if self.try_acquire(&next) {
                break;
            }
            let _ = futex_wait(&self.changed, seen, None);
        }
        self.sleepers.fetch_sub(1, Ordering::SeqCst);
    }

    fn released(&self) {
        if self.sleepers.load(Ordering::SeqCst) > 0 {
            self.changed.fetch_add(1, Ordering::SeqCst);
            futex_wake(&self.changed, u32::MAX);
        }
    }
}

impl<T: Default> Default for RwLock<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: ?Sized> Deref for RwLockReadGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> Drop for RwLockReadGuard<'_, T> {
    fn drop(&mut self) {
        if self.lock.state.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.lock.released();
        }
    }
}

impl<T: ?Sized> Deref for RwLockWriteGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: ?Sized> Drop for RwLockWriteGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.state.store(0, Ordering::SeqCst);
        self.lock.released();
    }
}
