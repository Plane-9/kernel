//! Notes: short messages, like `interrupt` from Ctrl+C, posted to a process.
//! Without a handler a note ends the process.

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::{error::Result, raw};

static HANDLER: AtomicUsize = AtomicUsize::new(0);

/// Runs `handler` on each note, then resumes what the note interrupted;
/// a syscall it interrupted fails with EINTR.
pub fn notify(handler: fn(&str)) -> Result<()> {
    HANDLER.store(handler as *const () as usize, Ordering::SeqCst);
    raw::notify(trampoline as *const () as u64)
}

/// Lets notes end the process again.
pub fn reset() -> Result<()> {
    raw::notify(0)
}

extern "C" fn trampoline(saved: u64, note: *const u8, len: usize) -> ! {
    let note = unsafe { core::slice::from_raw_parts(note, len) };
    let handler = HANDLER.load(Ordering::SeqCst);
    if handler != 0 {
        let handler: fn(&str) = unsafe { core::mem::transmute(handler) };
        handler(core::str::from_utf8(note).unwrap_or(""));
    }
    raw::noted(saved)
}
