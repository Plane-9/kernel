// SPDX-License-Identifier: MPL-2.0

//! Anonymous pipes: a bounded buffer with one read end and one write end.

use alloc::{collections::VecDeque, sync::Arc};
use core::{
    fmt,
    sync::atomic::{AtomicBool, Ordering},
};

use abi::poll_events as events;

use crate::{
    fs::{FileSystemError, Result, poll},
    task::WaitQueue,
};

const CAPACITY: usize = 4096;

pub struct Pipe {
    data: spin::Mutex<VecDeque<u8>>,
    read_closed: AtomicBool,
    write_closed: AtomicBool,
    readable: WaitQueue,
    writable: WaitQueue,
}

/// One end of a pipe. Dropping it closes that end: readers then see EOF, writers `BrokenPipe`.
pub enum End {
    Read(Arc<Pipe>),
    Write(Arc<Pipe>),
}

pub fn pipe() -> (End, End) {
    let pipe = Arc::new(Pipe {
        data: spin::Mutex::new(VecDeque::new()),
        read_closed: AtomicBool::new(false),
        write_closed: AtomicBool::new(false),
        readable: WaitQueue::new(),
        writable: WaitQueue::new(),
    });
    (End::Read(pipe.clone()), End::Write(pipe))
}

impl End {
    pub fn poll(&self) -> i16 {
        match self {
            End::Read(pipe) => {
                let data = if pipe.data.lock().is_empty() {
                    0
                } else {
                    events::IN
                };
                let closed = pipe.write_closed.load(Ordering::Acquire);
                data | if closed { events::HUP } else { 0 }
            }
            End::Write(pipe) => {
                if pipe.read_closed.load(Ordering::Acquire) {
                    events::ERR
                } else if pipe.data.lock().len() < CAPACITY {
                    events::OUT
                } else {
                    0
                }
            }
        }
    }

    /// Blocks until there is data; 0 once the write end is closed and the buffer is empty.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let End::Read(pipe) = self else {
            return Err(FileSystemError::PermissionDenied);
        };
        if buf.is_empty() {
            return Ok(0);
        }
        let n = pipe.readable.wait_until(|| {
            let mut data = pipe.data.lock();
            if data.is_empty() {
                return pipe.write_closed.load(Ordering::Acquire).then_some(0);
            }
            let n = buf.len().min(data.len());
            for (dst, src) in buf.iter_mut().zip(data.drain(..n)) {
                *dst = src;
            }
            Some(n)
        })?;
        pipe.writable.wake_all();
        poll::notify();
        Ok(n)
    }

    /// Blocks until there is room; may write less than `buf`.
    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        let End::Write(pipe) = self else {
            return Err(FileSystemError::PermissionDenied);
        };
        if buf.is_empty() {
            return Ok(0);
        }
        let written = pipe.writable.wait_until(|| {
            if pipe.read_closed.load(Ordering::Acquire) {
                return Some(Err(FileSystemError::BrokenPipe));
            }
            let mut data = pipe.data.lock();
            let n = (CAPACITY - data.len()).min(buf.len());
            if n == 0 {
                return None;
            }
            data.extend(&buf[..n]);
            Some(Ok(n))
        })?;
        pipe.readable.wake_all();
        poll::notify();
        written
    }
}

impl Drop for End {
    fn drop(&mut self) {
        match self {
            End::Read(pipe) => {
                pipe.read_closed.store(true, Ordering::Release);
                pipe.writable.wake_all();
            }
            End::Write(pipe) => {
                pipe.write_closed.store(true, Ordering::Release);
                pipe.readable.wake_all();
            }
        }
        poll::notify();
    }
}

impl fmt::Debug for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            End::Read(_) => "pipe read end",
            End::Write(_) => "pipe write end",
        })
    }
}
