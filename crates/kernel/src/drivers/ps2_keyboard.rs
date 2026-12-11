// SPDX-License-Identifier: MPL-2.0

//! PS/2 keyboard.
//!
//! The firmware leaves the keyboard enabled and translating to scancode set 1,
//! so no setup is needed. The IRQ handler only reads the raw scancode byte;
//! decoding it (e.g. with `pc_keyboard`) is the input service's job and runs
//! outside interrupt context.

use x86_64::instructions::port::Port;
use x86_64::structures::idt::InterruptStackFrame;

use crate::{
    arch::interrupts::{self, Irq},
    input::keyboard::{KEYBOARD_HANDLER, KEYBOARD_WAIT},
};

/// PS/2 controller data port.
const DATA_PORT: u16 = 0x60;

/// Reads the pending scancode byte. Must be read on every IRQ1, or the
/// controller will not raise another one.
fn read_scancode() -> u8 {
    let mut port: Port<u8> = Port::new(DATA_PORT);
    unsafe { port.read() }
}

pub(crate) extern "x86-interrupt" fn handler(_stack_frame: InterruptStackFrame) {
    let scancode = read_scancode();

    KEYBOARD_HANDLER.lock().push_scan_code(scancode);
    KEYBOARD_WAIT.wake_all();

    interrupts::end_of_interrupt(Irq::Keyboard);
}
