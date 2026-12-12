use plane9_abi::sysnum;

use crate::error::{Error, Result, check};

#[inline(always)]
pub unsafe fn syscall3(num: u64, a: u64, b: u64, c: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") num as i64 => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            options(nostack)
        );
    }
    ret
}

#[inline(always)]
pub unsafe fn syscall4(num: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") num as i64 => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            options(nostack)
        );
    }
    ret
}

pub fn exit(code: i32) -> ! {
    unsafe {
        syscall3(sysnum::EXIT, code as u64, 0, 0);
    }
    loop {}
}

pub fn brk(new: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::BRK, new, 0, 0) })
}

pub fn sbrk(n: u64) -> Result<u64> {
    let cur = brk(0)?;
    brk(cur.checked_add(n).ok_or(Error::EINVAL)?)?;
    Ok(cur)
}

#[cfg(feature = "spawn")]
pub fn spawn(path: &str, args: &[&str]) -> Result<u64> {
    use alloc::string::String;

    let bytes = path.as_bytes();
    let mut nul_sep = String::new();
    for arg in args {
        nul_sep.push_str(arg);
        nul_sep.push('\0');
    }
    check(unsafe {
        syscall4(
            sysnum::SPAWN,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            nul_sep.as_ptr() as u64,
            nul_sep.len() as u64,
        )
    })
}

#[cfg(feature = "spawn")]
pub fn wait(pid: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::WAIT, pid, 0, 0) })
}
