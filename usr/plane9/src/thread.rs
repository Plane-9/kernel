//! Threads: tasks of one process, sharing its memory, files, namespace and working directory.
//! Killing or exiting the process ends all of them, and a panic in any ends the process.

use alloc::{boxed::Box, sync::Arc, vec};

use crate::{
    error::{Error, Result},
    raw,
    sync::Mutex,
    sys,
};

const STACK_SIZE: usize = 64 * 1024;

pub struct JoinHandle<T> {
    pid: u64,
    stack: Option<Box<[u8]>>,
    result: Arc<Mutex<Option<T>>>,
}

pub fn spawn<F, T>(f: F) -> Result<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let result = Arc::new(Mutex::new(None));
    let slot = result.clone();
    let main: Box<dyn FnOnce()> = Box::new(move || *slot.lock() = Some(f()));
    let arg = Box::into_raw(Box::new(main));

    let stack = vec![0u8; STACK_SIZE].into_boxed_slice();
    let top = (stack.as_ptr() as u64 + STACK_SIZE as u64) & !15;
    match unsafe { raw::rfork_thread(abi::rfork_flags::RFPROC, top, start, arg as u64) } {
        Ok(pid) => Ok(JoinHandle {
            pid,
            stack: Some(stack),
            result,
        }),
        Err(err) => {
            drop(unsafe { Box::from_raw(arg) });
            Err(err)
        }
    }
}

extern "C" fn start(arg: u64) -> ! {
    let main = unsafe { Box::from_raw(arg as *mut Box<dyn FnOnce()>) };
    main();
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
        drop(self.stack.take());
        self.result.lock().take().ok_or(Error::ECHILD)
    }
}

impl<T> Drop for JoinHandle<T> {
    /// The thread may still run on its stack, so an unjoined one keeps it.
    fn drop(&mut self) {
        if let Some(stack) = self.stack.take() {
            core::mem::forget(stack);
        }
    }
}
