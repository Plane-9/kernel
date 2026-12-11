// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, vec::Vec};
use core::{
    fmt::{self, Write},
    sync::atomic::{AtomicU64, Ordering},
};

use super::parse::Redirect;
use crate::fs::{self, File, Path, PathExt};

pub const CONSOLE: &str = "/dev/cons";
const TEMP_DIR: &str = "/tmp";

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
    ($io:expr, $($arg:tt)*) => {
        return Err($io.report(format_args!($($arg)*)))
    };
}
pub(super) use fail;

pub struct Io {
    pub stdin: File,
    pub stdout: File,
    pub stderr: File,
    /// Here-document files, removed when the command ends.
    temps: Vec<Path>,
}

impl Io {
    pub fn console() -> fs::Result<Self> {
        let console = Path::new(CONSOLE)?;
        let output = File::options().write(true);
        Ok(Self {
            stdin: File::open(&console)?,
            stdout: output.open(&console)?,
            stderr: output.open(&console)?,
            temps: Vec::new(),
        })
    }

    pub fn redirect(&mut self, cwd: &Path, redirect: &Redirect) -> fs::Result<()> {
        match redirect {
            Redirect::In(target) => self.stdin = File::open(&cwd.join(target))?,
            Redirect::Out(target) => self.stdout = File::create(&cwd.join(target))?,
            Redirect::Append(target) => {
                let options = File::options().append(true).create(true);
                self.stdout = options.open(&cwd.join(target))?;
            }
            Redirect::Here { body, .. } => {
                let path = temp_path()?;
                let mut file = File::options().write(true).create_new(true).open(&path)?;
                self.temps.push(path.clone());
                file.write_all(body.as_bytes())?;
                self.stdin = File::open(&path)?;
            }
        }
        Ok(())
    }

    /// Writes an error line to stderr, for commands that keep going after a failure.
    pub fn report(&mut self, args: fmt::Arguments) -> Failed {
        let _ = self.stderr.write_fmt(args);
        let _ = self.stderr.write_str("\n");
        Failed
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        for path in &self.temps {
            let _ = fs::remove(path);
        }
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

pub fn is_terminal(file: &File) -> bool {
    file.path().as_str() == CONSOLE
}

/// Reads up to and without the next `\n`. `None` at end of file.
pub fn read_line(file: &mut File) -> fs::Result<Option<String>> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match file.read(&mut byte)? {
            0 if line.is_empty() => return Ok(None),
            0 => break,
            _ if byte[0] == b'\n' => break,
            _ => line.push(byte[0]),
        }
    }
    Ok(Some(String::from_utf8_lossy(&line).into_owned()))
}

pub fn copy(from: &mut File, to: &mut File) -> fs::Result<u64> {
    let mut buf = [0u8; 512];
    let mut total = 0;
    loop {
        match from.read(&mut buf)? {
            0 => return Ok(total),
            n => {
                to.write_all(&buf[..n])?;
                total += n as u64;
            }
        }
    }
}
