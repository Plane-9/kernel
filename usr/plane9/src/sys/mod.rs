use plane9_abi::rfork_flags::{RFFD, RFPROC};

use crate::{
    error::{Error, Result},
    fs::File,
    raw,
};

pub fn exit(code: i32) -> ! {
    raw::exit(code);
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

#[cfg(feature = "spawn")]
pub fn wait(pid: u64, flags: u64) -> Result<i32> {
    let mut status = 0;
    raw::wait(pid, Some(&mut status), flags)?;

    Ok(status)
}

pub fn dup(fd: u64) -> Result<u64> {
    raw::dup(fd)
}

pub fn dup2(fd: u64, new_fd: u64) -> Result<()> {
    raw::dup2(fd, new_fd)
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

pub fn kill(pid: u64, sig: u64) -> Result<()> {
    raw::kill(pid, sig)
}

pub fn deffsp(path: &str, chan_fd: u64) -> Result<()> {
    raw::deffsp(path, chan_fd)
}

pub fn getpid() -> Result<u64> {
    raw::getpid()
}

pub fn rfork(flags: u64) -> Result<u64> {
    raw::rfork(flags)
}

pub fn fork() -> Result<u64> {
    rfork(RFPROC | RFFD)
}
