use abi::{Stat, sysnum};

use crate::error::{Result, check};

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

#[inline(always)]
pub unsafe fn syscall5(num: u64, a: u64, b: u64, c: u64, d: u64, e: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") num as i64 => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            in("r8") e,
            options(nostack)
        );
    }
    ret
}

#[inline(always)]
pub unsafe fn syscall6(num: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") num as i64 => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            in("r8") e,
            in("r9") f,
            options(nostack)
        );
    }
    ret
}

pub fn exit(code: i32) -> ! {
    unsafe { syscall3(sysnum::EXIT, code as u64, 0, 0) };
    loop {}
}

pub fn write(fd: u64, buf: &[u8]) -> Result<usize> {
    check(unsafe { syscall3(sysnum::WRITE, fd, buf.as_ptr() as u64, buf.len() as u64) })
}

pub fn read(fd: u64, buf: &mut [u8]) -> Result<usize> {
    check(unsafe { syscall3(sysnum::READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64) })
}

pub fn open(path: &str, flags: u64) -> Result<u64> {
    let bytes = path.as_bytes();
    check(unsafe {
        syscall3(
            sysnum::OPEN,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            flags,
        )
    })
}

pub fn close(fd: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::CLOSE, fd, 0, 0) })?;
    Ok(())
}

pub fn brk(new: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::BRK, new, 0, 0) })
}

pub fn spawn(path: &str, args: &[&str], fds: &[(u64, u64)]) -> Result<u64> {
    let bytes = path.as_bytes();
    let nul_sep = to_null_separated(args, true);
    let fds_ptr = fds.as_ptr() as u64;
    let fds_len = fds.len() as u64;

    check(unsafe {
        syscall6(
            sysnum::SPAWN,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            nul_sep.as_ptr() as u64,
            nul_sep.len() as u64,
            fds_ptr,
            fds_len,
        )
    })
}

#[cfg(feature = "spawn")]
pub fn exec(path: &str, args: &[&str]) -> Result<()> {
    let bytes = path.as_bytes();
    let nul_sep = to_null_separated(args, true);
    check::<u64>(unsafe {
        syscall4(
            sysnum::EXEC,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            nul_sep.as_ptr() as u64,
            nul_sep.len() as u64,
        )
    })?;
    Ok(())
}

pub fn wait(pid: u64, status: Option<&mut i32>, flags: u64) -> Result<u64> {
    let status_ptr = status.map_or(0, |s| s as *mut i32 as u64);
    check(unsafe { syscall3(sysnum::WAIT, pid, status_ptr, flags) })
}

pub fn create(path: &str, args: &[&str]) -> Result<()> {
    let bytes = path.as_bytes();
    let nul_sep = to_null_separated(args, false);

    check::<u64>(unsafe {
        syscall4(
            sysnum::CREATE,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            nul_sep.as_ptr() as u64,
            nul_sep.len() as u64,
        )
    })?;
    Ok(())
}

pub fn remove(path: &str) -> Result<()> {
    let bytes = path.as_bytes();
    check::<u64>(unsafe {
        syscall3(sysnum::REMOVE, bytes.as_ptr() as u64, bytes.len() as u64, 0)
    })?;
    Ok(())
}

pub fn chmod(path: &str, mode: u32) -> Result<()> {
    let bytes = path.as_bytes();
    check::<u64>(unsafe {
        syscall3(
            sysnum::CHMOD,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            mode as u64,
        )
    })?;
    Ok(())
}

pub fn seek(fd: u64, offset: i64, whence: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::SEEK, fd, offset as u64, whence) })
}

pub fn dup(fd: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::DUP, fd, 0, 0) })
}

pub fn dup2(old_fd: u64, new_fd: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::DUP2, old_fd, new_fd, 0) })?;
    Ok(())
}

pub fn pipe() -> Result<(u64, u64)> {
    let mut fds = [0u32; 2];
    check::<u64>(unsafe { syscall3(sysnum::PIPE, fds.as_mut_ptr() as u64, 0, 0) })?;
    Ok((fds[0] as u64, fds[1] as u64))
}

pub fn chdir(path: &str) -> Result<()> {
    let bytes = path.as_bytes();
    check::<u64>(unsafe { syscall3(sysnum::CHDIR, bytes.as_ptr() as u64, bytes.len() as u64, 0) })?;
    Ok(())
}

pub fn stat(path: &str) -> Result<Stat> {
    let mut stat = Stat {
        struct_size: size_of::<Stat>() as u32,
        ..Default::default()
    };
    let bytes = path.as_bytes();
    check::<u64>(unsafe {
        syscall3(
            sysnum::STAT,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            &mut stat as *mut Stat as u64,
        )
    })?;
    Ok(stat)
}

pub fn fstat(fd: u64) -> Result<Stat> {
    let mut stat = Stat {
        struct_size: size_of::<Stat>() as u32,
        ..Default::default()
    };
    check::<u64>(unsafe { syscall3(sysnum::FSTAT, fd, &mut stat as *mut Stat as u64, 0) })?;
    Ok(stat)
}

pub fn rename(old_path: &str, new_path: &str) -> Result<()> {
    let old_bytes = old_path.as_bytes();
    let new_bytes = new_path.as_bytes();
    check::<u64>(unsafe {
        syscall4(
            sysnum::RENAME,
            old_bytes.as_ptr() as u64,
            old_bytes.len() as u64,
            new_bytes.as_ptr() as u64,
            new_bytes.len() as u64,
        )
    })?;
    Ok(())
}

pub fn getpid() -> Result<u64> {
    check(unsafe { syscall3(sysnum::GETPID, 0, 0, 0) })
}

pub fn yield_now() -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::YIELD, 0, 0, 0) })?;
    Ok(())
}

pub fn sleep(ms: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::SLEEP, ms, 0, 0) })?;
    Ok(())
}

pub fn kill(pid: u64, reason: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::KILL, pid, reason, 0) })?;
    Ok(())
}

pub fn deffsp(name: &str, chan_fd: u64) -> Result<()> {
    let bytes = name.as_bytes();
    check::<u64>(unsafe {
        syscall3(
            sysnum::DEFFSP,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            chan_fd,
        )
    })?;
    Ok(())
}

pub fn fsync(fd: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::FSYNC, fd, 0, 0) })?;
    Ok(())
}

pub fn rfork(flags: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::RFORK, flags, 0, 0) })
}

fn to_null_separated<T: AsRef<str>>(args: &[T], null_terminated: bool) -> alloc::string::String {
    let mut nul_sep = alloc::string::String::new();
    for (i, arg) in args.iter().enumerate() {
        nul_sep.push_str(arg.as_ref());
        if null_terminated || i < args.len() - 1 {
            nul_sep.push('\0');
        }
    }
    nul_sep
}
