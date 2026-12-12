use plane9_abi::{open_flags as of, sysnum};

use crate::{
    error::{Result, check},
    sys,
};

pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    pub truncate: bool,
    pub append: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Self {
            read: false,
            write: false,
            create: false,
            truncate: false,
            append: false,
        }
    }

    fn bits(&self) -> u64 {
        let mut f = 0;
        if self.read {
            f |= of::READ;
        }
        if self.write {
            f |= of::WRITE;
        }
        if self.create {
            f |= of::CREATE;
        }
        if self.truncate {
            f |= of::TRUNC;
        }
        if self.append {
            f |= of::APPEND;
        }
        f
    }

    pub fn read(mut self, read: bool) -> Self {
        self.read = read;
        self
    }

    pub fn write(mut self, write: bool) -> Self {
        self.write = write;
        self
    }

    pub fn create(mut self, create: bool) -> Self {
        self.create = create;
        self
    }

    pub fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }

    pub fn append(mut self, append: bool) -> Self {
        self.append = append;
        self
    }
}

pub fn open(path: &str, options: OpenOptions) -> Result<File> {
    let fd = check(unsafe {
        sys::syscall3(
            sysnum::OPEN,
            path.as_ptr() as u64,
            path.len() as u64,
            options.bits(),
        )
    })?;

    Ok(File::new(fd as u64))
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct File {
    pub fd: u64,
}

impl File {
    pub(crate) fn new(fd: u64) -> Self {
        Self { fd }
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let n = check(unsafe {
            sys::syscall3(
                sysnum::READ,
                self.fd,
                buf.as_mut_ptr() as u64,
                buf.len() as u64,
            )
        })?;
        Ok(n as usize)
    }

    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        let n = check(unsafe {
            sys::syscall3(
                sysnum::WRITE,
                self.fd,
                buf.as_ptr() as u64,
                buf.len() as u64,
            )
        })?;
        Ok(n as usize)
    }

    pub fn fd(&self) -> u64 {
        self.fd
    }
}

impl core::fmt::Write for File {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write(s.as_bytes()).map_err(|_| core::fmt::Error)?;
        Ok(())
    }
}
