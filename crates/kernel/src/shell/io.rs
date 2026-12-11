// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, sync::Arc, vec::Vec};
use core::{
    fmt::{self, Write},
    sync::atomic::{AtomicU64, Ordering},
};

use spin::Mutex;

use super::parse::Redirect;
use crate::{
    fs::{self, File, FileSystemError, Path, PathExt},
    task::{self, Fd, FdTable},
};

pub const CONSOLE: &str = "/dev/cons";
const TEMP_DIR: &str = "/tmp";

pub const STDIN: Fd = 0;
pub const STDOUT: Fd = 1;
pub const STDERR: Fd = 2;

/// A command failed; its message was already written to stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

impl From<fmt::Error> for Failed {
    fn from(_: fmt::Error) -> Self {
        Failed
    }
}

pub type Status = Result<(), Failed>;

/// Writes the message to stderr and returns `Err(Failed)` from the command.
macro_rules! fail {
    ($($arg:tt)*) => {
        return Err($crate::shell::io::report(format_args!($($arg)*)))
    };
}
pub(super) use fail;

/// The current task's open file at `fd`.
pub fn file(fd: Fd) -> fs::Result<Arc<File>> {
    task::fds()
        .lock()
        .get(fd)
        .ok_or(FileSystemError::InvalidArgument)
}

/// Formats into one of the current task's descriptors: `writeln!(stdout(), ...)`.
pub struct Out(Fd);

pub fn stdout() -> Out {
    Out(STDOUT)
}

pub fn stderr() -> Out {
    Out(STDERR)
}

impl Write for Out {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let file = file(self.0).map_err(|_| fmt::Error)?;
        file.write_all(s.as_bytes()).map_err(|_| fmt::Error)
    }
}

/// Writes an error line to stderr, for commands that keep going after a failure.
pub fn report(args: fmt::Arguments) -> Failed {
    let mut err = stderr();
    let _ = err.write_fmt(args);
    let _ = err.write_str("\n");
    Failed
}

pub fn is_terminal(fd: Fd) -> bool {
    file(fd).is_ok_and(|file| file.path().is_some_and(|p| p.as_str() == CONSOLE))
}

/// Points a descriptor of `fds` at the redirect's target, resolved from the current directory.
/// Here-document files are added to `temps`, for the caller to remove.
pub fn redirect(fds: &mut FdTable, redirect: &Redirect, temps: &mut Vec<Path>) -> fs::Result<()> {
    let cwd = task::cwd();
    match redirect {
        Redirect::In(target) => fds.set(STDIN, File::open(&cwd.join(target))?),
        Redirect::Out(target) => fds.set(STDOUT, File::create(&cwd.join(target))?),
        Redirect::Append(target) => {
            let options = File::options().append(true).create(true);
            fds.set(STDOUT, options.open(&cwd.join(target))?);
        }
        Redirect::Here { body, .. } => {
            let path = temp_path()?;
            let mut file = File::options().write(true).create_new(true).open(&path)?;
            temps.push(path.clone());
            file.write_all(body.as_bytes())?;
            fds.set(STDIN, File::open(&path)?);
        }
    }
    Ok(())
}

pub fn remove_temps(temps: Vec<Path>) {
    for path in temps {
        let _ = fs::remove(&path);
    }
}

fn temp_path() -> fs::Result<Path> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = Path::new(TEMP_DIR)?;
    if !dir.exists() {
        fs::create_dir(&dir)?;
    }
    Ok(dir.join(&alloc::format!(
        "heredoc.{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Reads up to and without the next `\n`. `None` at end of file.
pub fn read_line(file: &File) -> fs::Result<Option<String>> {
    Ok(read_line_bytes(file)?.map(|mut line| {
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        String::from_utf8_lossy(&line).into_owned()
    }))
}

/// Reads up to and with the next `\n`; the last line of a file may lack it. `None` at end of file.
pub fn read_line_bytes(file: &File) -> fs::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match file.read(&mut byte)? {
            0 if line.is_empty() => return Ok(None),
            0 => return Ok(Some(line)),
            _ => line.push(byte[0]),
        }
        if byte[0] == b'\n' {
            return Ok(Some(line));
        }
    }
}

/// Copies until end of file, locking each side only while using it: reads can block.
pub fn copy(from: &File, to: &File) -> fs::Result<u64> {
    let mut buf = [0u8; 512];
    let mut total = 0;
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            return Ok(total);
        }
        to.write_all(&buf[..n])?;
        total += n as u64;
    }
}
