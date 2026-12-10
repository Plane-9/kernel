// SPDX-License-Identifier: MPL-2.0

//! Spurious interrupt handling.
//!
//! Each 8259 reports a spurious interrupt on its IRQ7 line (IRQ7 on the
//! primary, IRQ15 on the secondary). A spurious IRQ must NOT be acknowledged,
//! or the PIC would drop a real interrupt, so the handlers check the In-Service
//! Register first.

use x86_64::instructions::port::Port;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

use super::{
    EOI, PRIMARY_COMMAND_PORT, PRIMARY_OFFSET, SECONDARY_COMMAND_PORT, SECONDARY_OFFSET,
    notify_end_of_interrupt,
};

/// IRQ7: the primary PIC reports spurious interrupts on this line.
const SPURIOUS_PRIMARY_VECTOR: u8 = PRIMARY_OFFSET + 7;
/// IRQ15: the secondary PIC reports spurious interrupts on this line.
const SPURIOUS_SECONDARY_VECTOR: u8 = SECONDARY_OFFSET + 7;

/// OCW3 command that makes the next read of a PIC command port return its In-Service Register.
const READ_ISR: u8 = 0x0b;

pub(super) fn register_handlers(idt: &mut InterruptDescriptorTable) {
    idt[SPURIOUS_PRIMARY_VECTOR].set_handler_fn(spurious_primary_handler);
    idt[SPURIOUS_SECONDARY_VECTOR].set_handler_fn(spurious_secondary_handler);
}

/// Returns true if IRQ7 of the PIC at `command_port` is really in service.
fn irq7_in_service(command_port: u16) -> bool {
    let mut port: Port<u8> = Port::new(command_port);
    unsafe {
        port.write(READ_ISR);
        port.read() & 0x80 != 0
    }
}

extern "x86-interrupt" fn spurious_primary_handler(_stack_frame: InterruptStackFrame) {
    if irq7_in_service(PRIMARY_COMMAND_PORT) {
        notify_end_of_interrupt(SPURIOUS_PRIMARY_VECTOR);
    }
}

extern "x86-interrupt" fn spurious_secondary_handler(_stack_frame: InterruptStackFrame) {
    if irq7_in_service(SECONDARY_COMMAND_PORT) {
        notify_end_of_interrupt(SPURIOUS_SECONDARY_VECTOR);
    } else {
        // The secondary PIC's spurious IRQ still went through the primary's
        // cascade line (IRQ2), so the primary must be acknowledged directly.
        unsafe { Port::<u8>::new(PRIMARY_COMMAND_PORT).write(EOI) };
    }
}
