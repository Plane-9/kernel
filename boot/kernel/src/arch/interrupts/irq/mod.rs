// SPDX-License-Identifier: MPL-2.0

//! Hardware interrupt (IRQ) lines and their IDT wiring.
//!
//! The handlers themselves live in [`crate::drivers`].

use x86_64::structures::idt::InterruptDescriptorTable;

use crate::drivers::ps2_keyboard;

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
    let timer = crate::arch::syscall::timer_entry as *const () as u64;
    unsafe { idt[Irq::Timer.vector()].set_handler_addr(x86_64::VirtAddr::new(timer)) };
    idt[Irq::Keyboard.vector()].set_handler_fn(ps2_keyboard::handler);
}
