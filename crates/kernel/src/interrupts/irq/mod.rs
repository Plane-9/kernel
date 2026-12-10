// SPDX-License-Identifier: MPL-2.0

//! Hardware interrupt (IRQ) handlers.

mod keyboard;
mod timer;

use x86_64::structures::idt::InterruptDescriptorTable;

/// First IDT vector used for hardware IRQs; vectors below it are CPU exceptions.
pub const IRQ_BASE: u8 = 32;

/// Hardware IRQ lines we handle, numbered by their legacy ISA IRQ number.
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum Irq {
    Timer = 0,
    Keyboard = 1,
}

impl Irq {
    /// The IDT vector this IRQ is delivered on.
    pub const fn vector(self) -> u8 {
        IRQ_BASE + self as u8
    }
}

pub(super) fn register_handlers(idt: &mut InterruptDescriptorTable) {
    idt[Irq::Timer.vector()].set_handler_fn(timer::handler);
    idt[Irq::Keyboard.vector()].set_handler_fn(keyboard::handler);
}
