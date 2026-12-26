// SPDX-License-Identifier: MPL-2.0

//! Ending the machine.

use fsp::{FileSystemError, Result};
use x86_64::instructions::{interrupts::without_interrupts, port::Port};

use crate::drivers::fw_cfg;

/// The status of a machine that panicked, as Rust programs use.
pub const PANIC_STATUS: u8 = 101;

/// The `isa-debug-exit` device, which the runner adds.
const DEBUG_EXIT_PORT: u16 = 0xf4;
/// QEMU exits with `value * 2 + 1`, which must fit in a byte.
const MAX_STATUS: u8 = 126;

const DELAY_PORT: u16 = 0x80;
/// Writes to the delay port before giving up, each of about a microsecond.
const EXIT_WAIT: u32 = 1_000_000;

/// Ends the machine with `status`; those above 126 become 126. Only returns if it cannot.
pub fn off(status: u8) -> Result<()> {
    if fw_cfg::is_present() {
        // One more, since QEMU itself exits with 1 when it fails.
        let value = status.min(MAX_STATUS) as u32 + 1;
        without_interrupts(|| {
            // SAFETY: under QEMU only the exit device uses this port.
            unsafe { Port::new(DEBUG_EXIT_PORT).write(value) };
            // QEMU ends a little later, and nothing else should run until then.
            for _ in 0..EXIT_WAIT {
                // SAFETY: this port is only used for delays.
                unsafe { Port::new(DELAY_PORT).write(0u8) };
            }
        });
    }
    Err(FileSystemError::Unsupported)
}
