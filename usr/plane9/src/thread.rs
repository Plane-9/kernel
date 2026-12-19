//! Threads: tasks of one process, sharing its memory, files, namespace and working directory.
//! Killing or exiting the process ends all of them, and a panic in any ends the process.

use alloc::{boxed::Box, sync::Arc};
use core::sync::atomic::{AtomicU8, Ordering};

use abi::mmap_prot;

use crate::{
    error::{Error, Result},
    raw,
    sync::Mutex,
    sys, tls,
};

const STACK_SIZE: u64 = 64 * 1024;
const PAGE: u64 = 4096;

const RUNNING: u8 = 0;
const FINISHED: u8 = 1;
/// The handle was dropped, so the thread frees its own memory.
const DETACHED: u8 = 2;

/// A thread's memory: an unmapped guard page, its stack, then its thread-local storage.
#[derive(Clone, Copy)]
struct Memory {
    base: u64,
    len: u64,
}

impl Memory {
    fn new() -> Result<Self> {
        let len = PAGE + STACK_SIZE + tls::block_size().next_multiple_of(PAGE);
        let base = raw::mmap(len, mmap_prot::READ | mmap_prot::WRITE)?;
        // An overflow faults there instead of running into other memory.
        let _ = unsafe { raw::munmap(base, PAGE) };
        Ok(Self { base, len })
    }

    fn stack_top(&self) -> u64 {
        self.base + PAGE + STACK_SIZE
    }

    unsafe fn free(self) {
        let _ = unsafe { raw::munmap(self.base, self.len) };
    }
}

struct Start {
    main: Box<dyn FnOnce()>,
    tp: u64,
    memory: Memory,
    state: Arc<AtomicU8>,
}

pub struct JoinHandle<T> {
    pid: u64,
    memory: Memory,
    state: Arc<AtomicU8>,
    result: Arc<Mutex<Option<T>>>,
    joined: bool,
}

pub fn spawn<F, T>(f: F) -> Result<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let memory = Memory::new()?;
    let result = Arc::new(Mutex::new(None));
    let slot = result.clone();
    let state = Arc::new(AtomicU8::new(RUNNING));
    let start = Box::into_raw(Box::new(Start {
        main: Box::new(move || *slot.lock() = Some(f())),
        tp: unsafe { tls::init_block(memory.stack_top()) },
        memory,
        state: state.clone(),
    }));

    let flags = abi::rfork_flags::RFPROC;
    match unsafe { raw::rfork_thread(flags, memory.stack_top(), entry, start as u64) } {
        Ok(pid) => Ok(JoinHandle {
            pid,
            memory,
            state,
            result,
            joined: false,
        }),
        Err(err) => {
            drop(unsafe { Box::from_raw(start) });
            unsafe { memory.free() };
            Err(err)
        }
    }
}

extern "C" fn entry(arg: u64) -> ! {
    let start = unsafe { Box::from_raw(arg as *mut Start) };
    if raw::set_tls(start.tp).is_err() {
        raw::exit_thread(1);
    }
    let Start {
        main,
        memory,
        state,
        ..
    } = *start;
    main();
    let detached = state.swap(FINISHED, Ordering::SeqCst) == DETACHED;
    drop(state);
    if detached {
        unsafe { raw::munmap_and_exit_thread(memory.base, memory.len) };
    }
    raw::exit_thread(0)
}

impl<T> JoinHandle<T> {
    /// The thread's task id, which `/proc` lists it under.
    pub fn id(&self) -> u64 {
        self.pid
    }

    /// Waits for the thread; `Err` if it ended without returning.
    pub fn join(mut self) -> Result<T> {
        sys::wait(self.pid)?;
        self.joined = true;
        unsafe { self.memory.free() };
        self.result.lock().take().ok_or(Error::ECHILD)
    }
}

impl<T> Drop for JoinHandle<T> {
    fn drop(&mut self) {
        if self.joined {
            return;
        }
        // Past that check the thread no longer frees its memory, so it is freed here.
        if self.state.swap(DETACHED, Ordering::SeqCst) == FINISHED {
            let _ = sys::wait(self.pid);
            unsafe { self.memory.free() };
        }
    }
}
