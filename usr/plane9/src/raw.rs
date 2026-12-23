use abi::{CURRENT_OFFSET, SpawnArgs, Stat, StatChanges, sysnum};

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

pub fn futex(
    word: &core::sync::atomic::AtomicU32,
    op: u64,
    value: u32,
    timeout_ns: u64,
) -> Result<u64> {
    check(unsafe {
        syscall4(
            sysnum::FUTEX,
            word.as_ptr() as u64,
            op,
            value as u64,
            timeout_ns,
        )
    })
}

pub fn exit_thread(code: i32) -> ! {
    unsafe { syscall3(sysnum::EXIT, code as u64, abi::exit_flags::THREAD, 0) };
    loop {}
}

pub fn mmap(len: u64, prot: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::MMAP, len, prot, 0) })
}

/// Nothing may use the memory afterwards.
pub unsafe fn munmap(addr: u64, len: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::MUNMAP, addr, len, 0) })?;
    Ok(())
}

pub fn set_tls(addr: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::TLS, addr, 0, 0) })?;
    Ok(())
}

/// Unmaps the memory the calling thread runs on, its stack included, and ends the thread
/// without touching it again.
pub unsafe fn munmap_and_exit_thread(addr: u64, len: u64) -> ! {
    unsafe {
        core::arch::asm!(
            "int 0x80",
            "mov eax, {exit}",
            "xor edi, edi",
            "mov esi, {thread}",
            "int 0x80",
            "ud2",
            exit = const sysnum::EXIT,
            thread = const abi::exit_flags::THREAD,
            in("rax") sysnum::MUNMAP,
            in("rdi") addr,
            in("rsi") len,
            options(noreturn, nostack),
        );
    }
}

pub fn write(fd: u64, buf: &[u8]) -> Result<usize> {
    write_at(fd, buf, CURRENT_OFFSET)
}

pub fn write_at(fd: u64, buf: &[u8], offset: u64) -> Result<usize> {
    let (ptr, len) = (buf.as_ptr() as u64, buf.len() as u64);
    check(unsafe { syscall4(sysnum::WRITE, fd, ptr, len, offset) })
}

pub fn read(fd: u64, buf: &mut [u8]) -> Result<usize> {
    read_at(fd, buf, CURRENT_OFFSET)
}

pub fn read_at(fd: u64, buf: &mut [u8], offset: u64) -> Result<usize> {
    let (ptr, len) = (buf.as_mut_ptr() as u64, buf.len() as u64);
    check(unsafe { syscall4(sysnum::READ, fd, ptr, len, offset) })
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

/// Returns the new position; `whence` is one of `abi::seek_whence`.
pub fn seek(fd: u64, offset: i64, whence: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::SEEK, fd, offset as u64, whence) })
}

pub fn brk(new: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::BRK, new, 0, 0) })
}

pub fn spawn(path: &str, args: &[&str], fds: &[(u64, u64)]) -> Result<u64> {
    let args = to_null_separated(args, true);
    let env = current_env();
    let request = SpawnArgs {
        size: size_of::<SpawnArgs>() as u64,
        path: path.as_ptr() as u64,
        path_len: path.len() as u64,
        args: args.as_ptr() as u64,
        args_len: args.len() as u64,
        env: env.as_ptr() as u64,
        env_len: env.len() as u64,
        fdmap: fds.as_ptr() as u64,
        fdmap_len: size_of_val(fds) as u64,
    };
    check(unsafe { syscall3(sysnum::SPAWN, &raw const request as u64, 0, 0) })
}

pub fn current_env() -> alloc::string::String {
    let vars: alloc::vec::Vec<&str> = crate::env::vars().collect();
    to_null_separated(&vars, true)
}

#[cfg(feature = "spawn")]
pub fn exec(path: &str, args: &[&str], env: &str) -> Result<()> {
    let args = to_null_separated(args, true);
    check::<u64>(unsafe {
        syscall6(
            sysnum::EXEC,
            path.as_ptr() as u64,
            path.len() as u64,
            args.as_ptr() as u64,
            args.len() as u64,
            env.as_ptr() as u64,
            env.len() as u64,
        )
    })?;
    Ok(())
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

pub fn setstat(path: &str, changes: &StatChanges) -> Result<()> {
    let bytes = path.as_bytes();
    check::<u64>(unsafe {
        syscall3(
            sysnum::SETSTAT,
            bytes.as_ptr() as u64,
            bytes.len() as u64,
            changes as *const StatChanges as u64,
        )
    })?;
    Ok(())
}

pub fn pipe() -> Result<(u64, u64)> {
    let mut fds = [0u32; 2];
    check::<u64>(unsafe { syscall3(sysnum::PIPE, fds.as_mut_ptr() as u64, 0, 0) })?;
    Ok((fds[0] as u64, fds[1] as u64))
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

pub fn yield_now() -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::YIELD, 0, 0, 0) })?;
    Ok(())
}

pub fn sleep(ms: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::SLEEP, ms, 0, 0) })?;
    Ok(())
}

pub fn deffsp(name: &str) -> Result<u64> {
    let bytes = name.as_bytes();
    check(unsafe { syscall3(sysnum::DEFFSP, bytes.as_ptr() as u64, bytes.len() as u64, 0) })
}

pub fn fsync(fd: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::FSYNC, fd, 0, 0) })?;
    Ok(())
}

pub fn notify(handler: u64) -> Result<()> {
    check::<u64>(unsafe { syscall3(sysnum::NOTIFY, handler, 0, 0) })?;
    Ok(())
}

pub fn noted(saved: u64) -> ! {
    unsafe { syscall3(sysnum::NOTED, saved, 0, 0) };
    exit(-1);
}

pub fn rfork(flags: u64) -> Result<u64> {
    check(unsafe { syscall3(sysnum::RFORK, flags, 0, 0) })
}

/// Starts `entry(arg)` in a new process sharing this one's memory, on `stack`.
/// The child never returns here: it exits when `entry` does.
pub unsafe fn rfork_thread(
    flags: u64,
    stack: u64,
    entry: extern "C" fn(u64) -> !,
    arg: u64,
) -> Result<u64> {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            "test rax, rax",
            "jnz 2f",
            "xor ebp, ebp",
            "mov rdi, r13",
            "call r12",
            "ud2",
            "2:",
            inlateout("rax") sysnum::RFORK as i64 => ret,
            in("rdi") flags | abi::rfork_flags::RFMEM,
            in("rsi") stack,
            in("rdx") 0,
            in("r12") entry,
            in("r13") arg,
        );
    }
    check(ret)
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

pub fn poll(fds: &mut [abi::PollFd], timeout_ms: u64) -> Result<u64> {
    let (ptr, len) = (fds.as_mut_ptr() as u64, fds.len() as u64);
    check(unsafe { syscall3(sysnum::POLL, ptr, len, timeout_ms) })
}
