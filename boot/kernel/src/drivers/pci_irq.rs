// SPDX-License-Identifier: MPL-2.0

//! The interrupt lines of PCI devices. The handler only masks the line; the driver acknowledges the
//! device and unmasks it later.

use core::sync::atomic::{AtomicBool, Ordering};

use x86_64::structures::idt::InterruptStackFrame;

use crate::{
    arch::interrupts::{self, Irq, PCI_LINES},
    fs::poll,
};

/// Lines masked since they fired. All start masked.
static MASKED: [AtomicBool; 16] = [const { AtomicBool::new(true) }; 16];

pub(crate) extern "x86-interrupt" fn handler<const LINE: u8>(_stack_frame: InterruptStackFrame) {
    interrupts::set_masked(Irq::Pci(LINE), true);
    MASKED[LINE as usize].store(true, Ordering::Release);
    poll::notify();
    interrupts::end_of_interrupt(Irq::Pci(LINE));
}

/// An interrupt line, used by a single driver.
pub struct Line(u8);

impl Line {
    /// Returns `None` if `line` is not one we handle.
    pub fn new(line: u8) -> Option<Self> {
        PCI_LINES.contains(&line).then_some(Self(line))
    }

    /// Acknowledges the device and unmasks the line if it fired.
    /// The caller must then check the device again.
    pub fn rearm(&self, acknowledge: impl FnOnce()) -> bool {
        let fired = MASKED[self.0 as usize].swap(false, Ordering::AcqRel);
        if fired {
            acknowledge();
            interrupts::set_masked(Irq::Pci(self.0), false);
        }
        fired
    }
}
