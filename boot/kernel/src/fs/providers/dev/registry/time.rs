use alloc::{format, sync::Arc};

use crate::{
    fs::{
        Result,
        providers::dev::{Device, registry},
    },
    time::{TICKS_PER_SECOND, ticks},
};

pub struct Time;
impl Device for Time {
    /// Reads like a file holding `ticks ticks_per_second\n`; past its end is EOF.
    fn read(&self, _file: usize, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let now = format!("{} {}\n", ticks(), TICKS_PER_SECOND);
        let Some(rest) = usize::try_from(offset)
            .ok()
            .and_then(|o| now.as_bytes().get(o..))
        else {
            return Ok(0);
        };
        let n = buf.len().min(rest.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

pub fn register() -> Result<()> {
    let time = Arc::new(Time);
    registry::register("time", time)?;
    Ok(())
}
