// SPDX-License-Identifier: MPL-2.0

//! Input devices, decoded into kernel-level events.

pub mod keyboard;

use alloc::vec::Vec;

use spin::Mutex;

pub use keyboard::{Key, Keyboard};

use crate::{print, task};
use keyboard::{KEYBOARD_HANDLER, KEYBOARD_WAIT};

/// The tasks Ctrl+C kills: the job the shell is waiting for.
static FOREGROUND: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Makes `ids` the foreground job; an empty slice means the shell is in front.
pub fn set_foreground(ids: &[u64]) {
    let mut foreground = FOREGROUND.lock();
    foreground.clear();
    foreground.extend_from_slice(ids);
}

/// Decodes scancodes into keys; Ctrl+C kills the foreground job instead, if any.
pub fn spawn_service() {
    task::spawn("input", || {
        loop {
            let decoded = KEYBOARD_WAIT.wait_until(|| KEYBOARD_HANDLER.lock().next_key());
            let Ok(key) = decoded else { continue };
            if key == Key::Control('c') && interrupt_foreground() {
                continue;
            }
            keyboard::push_key(key);
        }
    });
}

/// Kills the foreground job. False if there is none.
fn interrupt_foreground() -> bool {
    let job = core::mem::take(&mut *FOREGROUND.lock());
    if job.is_empty() {
        return false;
    }
    print!("^C\n");
    for id in job {
        let _ = task::kill(id);
    }
    true
}
