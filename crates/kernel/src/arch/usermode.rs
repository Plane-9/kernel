use alloc::vec::Vec;

use crate::arch::gdt;

pub unsafe fn enter_user(rip: u64, stack: u64) -> ! {
    let (cs, ss) = gdt::user_selectors();
    unsafe {
        core::arch::asm!(
            "push {ss}",
            "push {stack}",
            "push {rflags}",
            "push {cs}",
            "push {rip}",
            "iretq",
            ss = in(reg) ss.0 as u64,
            stack = in(reg) stack,
            rflags = in(reg) 0x202u64,
            cs = in(reg) cs.0 as u64,
            rip = in(reg) rip,
            options(noreturn)
        )
    }
}
