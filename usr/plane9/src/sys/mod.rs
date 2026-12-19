use abi::rfork_flags::{RFFD, RFNOTEG, RFPROC};
use alloc::format;

use crate::{
    error::{Error, Result},
    fs::{self, File, OpenOptions},
    raw,
};

/// Ends the whole process, every thread included.
pub fn exit(code: i32) -> ! {
    raw::exit(code);
}

pub use abi::mmap_prot;

/// Maps `len` bytes of zeroed memory, rounded up to pages, with `mmap_prot` permissions.
pub fn mmap(len: usize, prot: u64) -> Result<*mut u8> {
    raw::mmap(len as u64, prot).map(|addr| addr as *mut u8)
}

/// Nothing may use the memory afterwards.
pub unsafe fn munmap(ptr: *mut u8, len: usize) -> Result<()> {
    unsafe { raw::munmap(ptr as u64, len as u64) }
}

pub fn brk(new: u64) -> Result<u64> {
    raw::brk(new)
}

pub fn sbrk(n: u64) -> Result<u64> {
    let cur = brk(0)?;
    brk(cur.checked_add(n).ok_or(Error::EINVAL)?)?;
    Ok(cur)
}

#[cfg(feature = "spawn")]
pub fn spawn(path: &str, args: &[&str], fds: &[(u64, u64)]) -> Result<u64> {
    raw::spawn(path, args, fds)
}

#[cfg(feature = "spawn")]
pub fn exec(path: &str, args: &[&str]) -> Result<()> {
    raw::exec(path, args)
}

/// Blocks until the child `pid` exits and returns its exit code.
#[cfg(feature = "spawn")]
pub fn wait(pid: u64) -> Result<i32> {
    let file = File::open(format!("/proc/self/wait/{}", pid))?;
    let mut buf = [0; 16];
    // The status is consumed by this read, so there is no second one.
    let n = file.read(&mut buf)?;
    core::str::from_utf8(&buf[..n])
        .ok()
        .and_then(|code| code.trim().parse().ok())
        .ok_or(Error::EINVAL)
}

/// Makes `new_fd` the same open file as `fd`, closing what `new_fd` held.
pub fn dup2(fd: u64, new_fd: u64) -> Result<()> {
    let ctrl = OpenOptions::new().write(true).open("/proc/self/ctrl")?;
    ctrl.write(format!("dup {} {}", fd, new_fd).as_bytes())?;
    if ctrl.fd == new_fd {
        // The control file was the one replaced at `new_fd`.
        core::mem::forget(ctrl);
    }
    Ok(())
}

/// Writes `command` to the control file of process `pid`.
pub fn control(pid: u64, command: &str) -> Result<()> {
    let ctrl = OpenOptions::new()
        .write(true)
        .open(format!("/proc/{}/ctrl", pid))?;
    ctrl.write(command.as_bytes())?;
    Ok(())
}

pub fn pipe() -> Result<(File, File)> {
    let (fdin, fdout) = raw::pipe()?;
    Ok((File { fd: fdin }, File { fd: fdout }))
}

pub fn yield_now() -> Result<()> {
    raw::yield_now()
}

pub fn sleep(ms: u64) -> Result<()> {
    raw::sleep(ms)
}

pub fn kill(pid: u64) -> Result<()> {
    control(pid, "dead")
}

pub fn note(pid: u64, note: &str) -> Result<()> {
    write_proc(pid, "note", note)
}

pub fn notepg(pid: u64, note: &str) -> Result<()> {
    write_proc(pid, "notepg", note)
}

/// Moves process `pid` into `group`: its own id, or a group some process is in.
pub fn set_group(pid: u64, group: u64) -> Result<()> {
    control(pid, &format!("group {}", group))
}

pub fn getpgrp() -> Result<u64> {
    status_field("group")
}

fn write_proc(pid: u64, name: &str, text: &str) -> Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .open(format!("/proc/{}/{}", pid, name))?;
    file.write(text.as_bytes())?;
    Ok(())
}

/// Defines the provider type `name`; serve it through the returned channel with `srv::serve`.
pub fn deffsp(name: &str) -> Result<File> {
    Ok(File::new(raw::deffsp(name)?))
}

pub fn getpid() -> Result<u64> {
    status_field("process")
}

fn status_field(name: &str) -> Result<u64> {
    let status = fs::read_to_string("/proc/self/status")?;
    status
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
        .and_then(|value| value.parse().ok())
        .ok_or(Error::EINVAL)
}

pub fn rfork(flags: u64) -> Result<u64> {
    raw::rfork(flags)
}

pub fn fork() -> Result<u64> {
    rfork(RFPROC | RFFD)
}

/// Like `fork`, with the child leading a new note group.
pub fn fork_group() -> Result<u64> {
    rfork(RFPROC | RFFD | RFNOTEG)
}
