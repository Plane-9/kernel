use alloc::sync::Arc;
use plane9_abi::{errno::*, open_flags as of, sysnum};
use x86_64::instructions::interrupts;

use crate::{
    arch::syscall::Regs,
    fs,
    memory::space::{USER_BASE, USER_END},
    serial_println, task,
};

type SysResult = Result<u64, i64>;

pub extern "C" fn dispatch(regs: &mut Regs) {
    interrupts::enable();
    let res: SysResult = match regs.rax {
        sysnum::EXIT => task::exit_with(regs.rdi as i32),
        sysnum::WRITE => sys_write(regs.rdi, regs.rsi, regs.rdx),
        sysnum::READ => sys_read(regs.rdi, regs.rsi, regs.rdx),
        sysnum::OPEN => sys_open(regs.rdi, regs.rsi, regs.rdx),
        sysnum::CLOSE => sys_close(regs.rdi),
        sysnum::BRK => sys_brk(regs.rdi),
        sysnum::SPAWN => sys_spawn(regs.rdi, regs.rsi, regs.rdx, regs.r10),
        sysnum::WAIT => sys_wait(regs.rdi),
        _ => Err(ENOSYS),
    };
    regs.rax = match res {
        Ok(v) => v,
        Err(e) => (-e) as u64,
    };
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> SysResult {
    let buf = user_slice(ptr, len)?;
    let file = task::fds().lock().get(fd as _).ok_or(EBADF)?; // guard dropped here
    file.write(buf).map(|n| n as u64).map_err(|_| EIO)
}

fn sys_read(fd: u64, ptr: u64, len: u64) -> SysResult {
    let buf = user_slice_mut(ptr, len)?;
    // Never hold the fd table lock across the read: a blocking read on
    // /dev/cons would stall every other fd operation in this task.
    let file = task::fds().lock().get(fd as _).ok_or(EBADF)?;
    file.read(buf).map(|n| n as u64).map_err(|_| EIO)
}

fn sys_open(path_ptr: u64, path_len: u64, flags: u64) -> SysResult {
    let bytes = user_slice(path_ptr, path_len)?;
    let s = core::str::from_utf8(bytes).map_err(|_| EINVAL)?;
    let path = fs::Path::new(s).map_err(|_| EINVAL)?; // adjust to your Path API

    let opts = fs::OpenOptions::new();
    opts.read(flags & of::READ != 0)
        .write(flags & of::WRITE != 0); // + create/truncate/append if your OpenOptions has them

    // Resolution must go through the current task's namespace.
    let file = fs::open(&path, opts).map_err(|_| ENOENT)?;
    let fd = task::fds().lock().insert(file); // lowest free fd; add if missing
    Ok(fd as u64)
}

fn sys_close(fd: u64) -> SysResult {
    task::fds().lock().remove(fd as _).ok_or(EBADF)?; // add if missing; dropping the Arc closes it
    Ok(0)
}

fn sys_brk(new: u64) -> SysResult {
    let space = task::space().ok_or(EINVAL)?;
    let r = space.brk(new);
    r.ok_or(ENOMEM)
}

const MAX_PATH: u64 = 4096;
const MAX_ARGS: u64 = 64 * 1024;
const MAX_ELF: usize = 16 * 1024 * 1024;

fn sys_spawn(path_ptr: u64, path_len: u64, args_ptr: u64, args_len: u64) -> SysResult {
    if path_len > MAX_PATH || args_len > MAX_ARGS {
        return Err(E2BIG);
    }
    let bytes = user_slice(path_ptr, path_len)?;
    let s = core::str::from_utf8(bytes).map_err(|_| EINVAL)?;
    let path = fs::Path::new(s).map_err(|_| EINVAL)?;

    // Copy into kernel memory before doing anything slow.
    let args = user_slice(args_ptr, args_len)?.to_vec();
    if !args.is_empty() && args.last() != Some(&0) {
        return Err(EINVAL); // every argument must be NUL-terminated
    }

    let file = fs::open(&path, fs::OpenOptions::new().read(true)).map_err(|_| ENOENT)?;
    let buf = file.read_to_end().map_err(|_| EIO)?;
    if buf.len() > MAX_ELF {
        return Err(EFBIG);
    }

    crate::exec::spawn_elf(path.as_str(), Arc::from(buf), args)
        .map(|id| id as u64)
        .map_err(exec_errno)
}

fn exec_errno(e: crate::exec::ExecError) -> i64 {
    use crate::exec::ExecError::*;
    match e {
        Elf(_) | OutsideUserWindow => ENOEXEC,
        Map(_) | NoMemory => ENOMEM,
        ArgsTooBig => E2BIG,
    }
}

fn sys_wait(pid: u64) -> SysResult {
    let status = task::wait(pid).ok_or(ECHILD)?;
    Ok(status as u32 as u64)
}

fn check(ptr: u64, len: u64, write: bool) -> Result<(), i64> {
    if len == 0 {
        return Ok(());
    }
    let Some(end) = ptr.checked_add(len) else {
        return Err(EFAULT);
    };
    if ptr < USER_BASE || end > USER_END {
        return Err(EFAULT);
    }
    let ok = task::space().is_some_and(|s| s.is_user_range_ok(ptr, len, write));
    if !ok {
        return Err(EFAULT);
    }
    Ok(())
}

fn user_slice(ptr: u64, len: u64) -> Result<&'static [u8], i64> {
    check(ptr, len, false)?;
    Ok(unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) })
}

fn user_slice_mut(ptr: u64, len: u64) -> Result<&'static mut [u8], i64> {
    check(ptr, len, true)?;
    Ok(unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len as usize) })
}
