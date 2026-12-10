// SPDX-License-Identifier: MPL-2.0

use lazy_static::lazy_static;
use x86_64::structures::idt::InterruptDescriptorTable;

use super::{controller, exceptions, irq};

lazy_static! {
    static ref IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        exceptions::register_handlers(&mut idt);
        irq::register_handlers(&mut idt);
        controller::register_handlers(&mut idt);
        idt
    };
}

pub fn load() {
    IDT.load();
}
