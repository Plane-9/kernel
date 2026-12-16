use alloc::sync::Arc;

use crate::{
    fs::{
        Permissions, Result,
        providers::dev::{Device, registry},
    },
    rng,
};

pub struct Random;

impl Device for Random {
    fn read(&self, _file: usize, _offset: u64, buf: &mut [u8]) -> Result<usize> {
        rng::fill(buf);
        Ok(buf.len())
    }

    fn write(&self, _file: usize, _offset: u64, buf: &[u8]) -> Result<usize> {
        Ok(buf.len())
    }

    fn perms(&self, _file: usize) -> Permissions {
        Permissions::from_octal(0o666)
    }
}

pub fn register() -> Result<()> {
    let random = Arc::new(Random);
    registry::register("random", random.clone())?;
    registry::register("urandom", random)?;
    Ok(())
}
