use x86_64::instructions::interrupts;

use crate::{
    arch::syscall::Regs,
    memory::space::{USER_BASE, USER_END},
    task,
};

pub extern "C" fn dispatch(regs: &mut Regs) {
    interrupts::enable();
    regs.rax = match regs.rax {
        0 => task::exit_with(regs.rdi as i32),
        1 => sys_write(regs.rdi, regs.rsi, regs.rdx),
        _ => u64::MAX,
    }
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> u64 {
    let Some(buf) = user_slice(ptr, len) else {
        return u64::MAX;
    };
    let Some(file) = task::fds().lock().get(fd as _) else {
        return u64::MAX;
    };
    file.write(buf).map_or(u64::MAX, |n| n as u64)
}

/// Rejects ranges outside the user slot, so a program can't make the kernel read kernel memory.
fn user_slice(ptr: u64, len: u64) -> Option<&'static [u8]> {
    let end = ptr.checked_add(len)?;
    (ptr >= USER_BASE && end <= USER_END)
        .then(|| unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) })
}
