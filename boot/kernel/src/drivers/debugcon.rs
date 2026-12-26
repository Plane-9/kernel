// SPDX-License-Identifier: MPL-2.0

//! The QEMU debug console: a port that takes output only.

use core::fmt;

use x86_64::instructions::interrupts::without_interrupts;

const PORT: u16 = 0xe9;

struct DebugCon;

impl fmt::Write for DebugCon {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        // SAFETY: only reads `text`, and nothing else uses the port.
        unsafe {
            core::arch::asm!(
                "rep outsb",
                in("dx") PORT,
                inout("rsi") text.as_ptr() => _,
                inout("rcx") text.len() => _,
                options(nostack, readonly, preserves_flags),
            );
        }
        Ok(())
    }
}

/// Writes to the debug console without mixing with the output of other tasks.
pub fn print(args: fmt::Arguments) {
    without_interrupts(|| {
        let _ = fmt::Write::write_fmt(&mut DebugCon, args);
    });
}
