#![no_std]
#![no_main]

use plane9::{entry, println};

entry!(main);

unsafe fn read_into_code(code: *mut u8) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") plane9_abi::sysnum::READ as i64 => result,
            in("rdi") 0u64,
            in("rsi") code as u64,
            in("rdx") 1u64,
            options(nostack)
        );
    }
    result
}

#[inline(never)]
fn main() {
    let code = main as *const () as *mut u8;
    let original = unsafe { code.read_volatile() };
    let result = unsafe { read_into_code(code) };
    let unchanged = unsafe { code.read_volatile() } == original;

    if result != -plane9_abi::errno::EFAULT || !unchanged {
        println!("wxtest: read into code was not rejected cleanly");
        plane9::sys::exit(1);
    }

    println!("wxtest: read into code rejected without modification; testing NX");
    unsafe {
        code.write_volatile(original ^ 0xff);
    }
}
