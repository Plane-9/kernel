// SPDX-License-Identifier: MPL-2.0

//! Hand-written ring 3 programs that exercise syscalls and fault handling.

use alloc::sync::Arc;
use x86_64::{
    VirtAddr,
    structures::paging::{Page, PageTableFlags},
};

use crate::{
    arch, fs,
    memory::space::{AddressSpace, USER_BASE},
    serial_println, task,
};

core::arch::global_asm!(
    ".section .rodata.user_test, \"a\"",
    "user_hello_start:",
    "mov eax, 1",
    "mov edi, 1",
    "lea rsi, [rip + 2f]",
    "mov edx, 18", // length of the message below
    "int 0x80",
    "mov eax, 0",
    "mov edi, 42",
    "int 0x80",
    "ud2", // exit never returns
    "2: .ascii \"hello from ring 3\\n\"",
    "user_hello_end:",
    "user_fault_start:",
    "hlt",
    "user_fault_end:",
    ".previous",
);

unsafe extern "C" {
    static user_hello_start: u8;
    static user_hello_end: u8;
    static user_fault_start: u8;
    static user_fault_end: u8;
}

fn program(start: &'static u8, end: &'static u8) -> &'static [u8] {
    let len = end as *const u8 as usize - start as *const u8 as usize;
    unsafe { core::slice::from_raw_parts(start, len) }
}

pub fn spawn_all() {
    let hello = program(unsafe { &user_hello_start }, unsafe { &user_hello_end });
    let fault = program(unsafe { &user_fault_start }, unsafe { &user_fault_end });

    // `wait` only sees children, so the programs are spawned from this task.
    task::spawn("user_test", move || {
        let id = spawn("hello", hello);
        serial_println!("user_test: hello exited with {:?}", task::wait(id));
        let id = spawn("fault", fault);
        serial_println!("user_test: fault exited with {:?}", task::wait(id));
    });
}

/// Runs `code` at `USER_BASE` in a fresh address space, with `/dev/cons` as fd 1.
fn spawn(name: &str, code: &'static [u8]) -> u64 {
    assert!(code.len() <= 4096);
    let space = AddressSpace::new().expect("no frames");
    let code_page = Page::containing_address(VirtAddr::new(USER_BASE));
    let stack_page = Page::containing_address(VirtAddr::new(USER_BASE + 0xF_F000));
    space.map(code_page, PageTableFlags::WRITABLE).unwrap();
    space.map(stack_page, PageTableFlags::WRITABLE).unwrap();

    task::spawn_user(name, Arc::new(space), move || {
        let path = fs::Path::new("/dev/cons").unwrap();
        let cons = fs::open(&path, fs::OpenOptions::new().write(true)).unwrap();
        {
            let fds = task::fds();
            let mut fds = fds.lock();
            fds.set(1, cons);
        }
        unsafe {
            // CR3 is already this task's, so the kernel can fill the page directly.
            core::ptr::copy_nonoverlapping(code.as_ptr(), USER_BASE as *mut u8, code.len());
            arch::usermode::enter_user(USER_BASE, USER_BASE + 0x10_0000);
        }
    })
}
