use alloc::sync::Arc;

use crate::fs::{
    Result,
    providers::dev::{Device, registry},
};

pub struct Null;
impl Device for Null {
    fn read(&self, _file: usize, _offset: u64, _buf: &mut [u8]) -> Result<usize> {
        Ok(0)
    }
    fn write(&self, _file: usize, _offset: u64, buf: &[u8]) -> Result<usize> {
        Ok(buf.len())
    }
}

pub fn register() -> Result<()> {
    let null = Arc::new(Null);
    registry::register("null", null)?;
    Ok(())
}
