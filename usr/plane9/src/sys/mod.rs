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
pub use abi::{PollFd, poll_events};

/// Blocks until one of `fds` is ready, or for `timeout_ms`, and returns how many are.
pub fn poll(fds: &mut [PollFd], timeout_ms: Option<u64>) -> Result<usize> {
    raw::poll(fds, timeout_ms.unwrap_or(u64::MAX)).map(|ready| ready as usize)
}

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
    raw::exec(path, args, &raw::current_env())
}

#[cfg(feature = "spawn")]
/// Like `exec`, with `env`'s `NAME=value` strings as the new environment.
pub fn exec_with_env(path: &str, args: &[&str], env: &[&str]) -> Result<()> {
    let env: alloc::string::String = env.iter().flat_map(|var| [var, "\0"]).collect();
    raw::exec(path, args, &env)
}

/// Blocks until the child `pid` ends. Returns its exit code, or 128 plus the signal number of
/// the note that ended it, as shells report it.
#[cfg(feature = "spawn")]
pub fn wait(pid: u64) -> Result<i32> {
    let file = File::open(format!("/proc/self/wait/{}", pid))?;
    let mut buf = [0; abi::NOTE_MAX + 16];
    // The status is consumed by this read, so there is no second one.
    let n = file.read(&mut buf)?;
    let end = core::str::from_utf8(&buf[..n]).map_err(|_| Error::EINVAL)?;
    match end.trim().split_once(' ') {
        Some((_, note)) => Ok(note_status(note)),
        None => end.trim().parse().map_err(|_| Error::EINVAL),
    }
}

#[cfg(feature = "spawn")]
fn note_status(note: &str) -> i32 {
    let signal = match note {
        "hangup" => 1,
        "interrupt" => 2,
        "quit" => 3,
        "illegal" => 4,
        "trap" => 5,
        "abort" => 6,
        "bus" => 7,
        "fpe" => 8,
        "kill" => 9,
        "usr1" => 10,
        "segv" => 11,
        "usr2" => 12,
        "pipe" => 13,
        "alarm" => 14,
        _ => 15,
    };
    128 + signal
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
