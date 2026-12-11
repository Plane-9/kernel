// SPDX-License-Identifier: MPL-2.0

use lazy_static::lazy_static;
use x86_64::{PrivilegeLevel, VirtAddr, structures::idt::InterruptDescriptorTable};

use crate::arch::syscall;

use super::{controller, exceptions, irq};

lazy_static! {
    static ref IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        exceptions::register_handlers(&mut idt);
        irq::register_handlers(&mut idt);
        controller::register_handlers(&mut idt);
        unsafe {
            idt[0x80]
                .set_handler_addr(VirtAddr::new(syscall::entry as *const () as usize as u64))
                .set_privilege_level(PrivilegeLevel::Ring3);
        }
        idt
    };
}

pub fn load() {
    IDT.load();
}
