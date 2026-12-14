use alloc::{string::String, vec::Vec};

use crate::{error::Result, fs::File, sys::exit};

pub static STDIN: File = File { fd: 0 };
pub static STDOUT: File = File { fd: 1 };
pub static STDERR: File = File { fd: 2 };

pub struct Stdin;
pub struct Stdout;
pub struct Stderr;

impl core::fmt::Write for Stdout {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        STDOUT.write(s.as_bytes()).map_err(|_| core::fmt::Error)?;
        Ok(())
    }
}
impl core::fmt::Write for Stderr {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        STDERR.write(s.as_bytes()).map_err(|_| core::fmt::Error)?;
        Ok(())
    }
}

impl Stdin {
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        STDIN.read(buf)
    }

    pub fn read_line(&self, buf: &mut String) -> Result<usize> {
        let mut byte = [0u8; 1];
        let mut total_read = 0;
        loop {
            let bytes_read = self.read(&mut byte)?;
            if bytes_read == 0 {
                break; // EOF
            }
            total_read += bytes_read;
            if byte[0] == b'\n' {
                break; // Newline
            }
            buf.push(byte[0] as char);
        }
        Ok(total_read)
    }
}

impl Stdout {
    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        STDOUT.write(buf)
    }
}

impl Stderr {
    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        STDERR.write(buf)
    }
}

pub fn _print(args: core::fmt::Arguments) {
    use core::fmt::Write;
    let _ = Stdout.write_fmt(args);
}

pub fn _eprint(args: core::fmt::Arguments) {
    use core::fmt::Write;
    let _ = Stderr.write_fmt(args);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::io::_print(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => {
        $crate::io::_eprint(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => {
        $crate::print!("\n")
    };

    ($($arg:tt)*) => {
        $crate::print!("{}\n", core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! eprintln {
    () => {
        $crate::eprint!("\n")
    };

    ($($arg:tt)*) => {
        $crate::eprint!("{}\n", core::format_args!($($arg)*))
    };
}
