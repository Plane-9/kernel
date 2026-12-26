// SPDX-License-Identifier: MPL-2.0

//! Hardware interrupt (IRQ) lines and their IDT wiring.
//!
//! The handlers themselves live in [`crate::drivers`].

use x86_64::structures::idt::InterruptDescriptorTable;

use crate::drivers::{pci_irq, ps2_keyboard};

/// First IDT vector used for hardware IRQs; vectors below it are CPU exceptions.
pub const IRQ_BASE: u8 = 32;

/// The lines firmware wires PCI devices to.
pub const PCI_LINES: [u8; 4] = [5, 9, 10, 11];

/// Hardware IRQ lines we handle.
#[derive(Debug, Clone, Copy)]
pub enum Irq {
    Timer,
    Keyboard,
    /// One of [`PCI_LINES`].
    Pci(u8),
}

impl Irq {
    /// Returns the legacy ISA IRQ number.
    pub const fn line(self) -> u8 {
        match self {
            Irq::Timer => 0,
            Irq::Keyboard => 1,
            Irq::Pci(line) => line,
        }
    }

    /// The IDT vector this IRQ is delivered on.
    pub const fn vector(self) -> u8 {
        IRQ_BASE + self.line()
    }
}

pub(super) fn register_handlers(idt: &mut InterruptDescriptorTable) {
    let timer = crate::arch::syscall::timer_entry as *const () as u64;
    unsafe { idt[Irq::Timer.vector()].set_handler_addr(x86_64::VirtAddr::new(timer)) };
    idt[Irq::Keyboard.vector()].set_handler_fn(ps2_keyboard::handler);
    idt[Irq::Pci(5).vector()].set_handler_fn(pci_irq::handler::<5>);
    idt[Irq::Pci(9).vector()].set_handler_fn(pci_irq::handler::<9>);
    idt[Irq::Pci(10).vector()].set_handler_fn(pci_irq::handler::<10>);
    idt[Irq::Pci(11).vector()].set_handler_fn(pci_irq::handler::<11>);
}
