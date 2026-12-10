// SPDX-License-Identifier: MPL-2.0

use x86_64::structures::idt::InterruptStackFrame;

use super::Irq;
use crate::interrupts::controller;
use crate::print;

pub(super) extern "x86-interrupt" fn handler(_stack_frame: InterruptStackFrame) {
    print!(".");
    controller::end_of_interrupt(Irq::Timer);
}
