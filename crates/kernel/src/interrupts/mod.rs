// SPDX-License-Identifier: MPL-2.0

//! Interrupt handling.
//!
//! - [`idt`]: builds and loads the Interrupt Descriptor Table.
//! - [`exceptions`]: CPU exception handlers (vectors 0..32).
//! - [`irq`]: hardware interrupt handlers (timer, keyboard, ...).
//! - [`pic`]: the legacy 8259 PIC.
//!
//! The rest of the interrupt code reaches the interrupt controller only
//! through the `controller` alias below. A replacement (e.g. an APIC module)
//! must provide the same interface:
//!
//! - `fn init()`: set up the controller and unmask the IRQs we handle.
//! - `fn register_handlers(idt: &mut InterruptDescriptorTable)`: install any
//!   controller-specific handlers (e.g. spurious interrupts).
//! - `fn end_of_interrupt(irq: irq::Irq)`: acknowledge a handled IRQ.

mod exceptions;
mod idt;
mod irq;
mod pic;

/// The active interrupt controller.
use self::pic as controller;

/// Loads the IDT and initializes the interrupt controller.
///
/// Interrupts are not enabled here; call
/// `interrupts::enable()` once the kernel is ready.
pub fn init() {
    idt::load();
    controller::init();
}

/// Enables interrupts. This is a convenience wrapper around
/// `x86_64::instructions::interrupts::enable()`.
/// 
/// Call only after interrupts::init() has been called and the kernel is ready to handle interrupts.
pub fn enable() {
    x86_64::instructions::interrupts::enable();
}
