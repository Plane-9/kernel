use alloc::sync::Arc;

use crate::{
    fs::{
        FileSystemError, Permissions, Result,
        providers::dev::{Device, registry},
    },
    power,
};

/// `/dev/power`: `off` ends the machine, and `off STATUS` also gives QEMU an exit status.
struct Power;

impl Device for Power {
    fn write(&self, _file: usize, _offset: u64, buf: &[u8]) -> Result<usize> {
        let command = core::str::from_utf8(buf).map_err(|_| FileSystemError::InvalidData)?;
        let mut words = command.split_whitespace();
        let status = match (words.next(), words.next(), words.next()) {
            (Some("off"), None, None) => 0,
            (Some("off"), Some(status), None) => status
                .parse()
                .map_err(|_| FileSystemError::InvalidArgument)?,
            _ => return Err(FileSystemError::InvalidArgument),
        };
        power::off(status)?;
        Ok(buf.len())
    }

    fn perms(&self, _file: usize) -> Permissions {
        Permissions::from_octal(0o200)
    }
}

pub fn register() -> Result<()> {
    registry::register("power", Arc::new(Power))?;
    Ok(())
}
