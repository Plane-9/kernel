use block::BlockDevice;

use crate::{Ext4Error, error::Result};

pub(crate) fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}

pub(crate) fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

pub(crate) fn read_bytes(dev: &dyn BlockDevice, offset: u64, out: &mut [u8]) -> Result<()> {
    if out.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size() as u64;
    let end = offset
        .checked_add(out.len() as u64)
        .ok_or(Ext4Error::Corrupt("read range overflows"))?;

    let first = offset / bs;
    let last = end.div_ceil(bs);
    let mut tmp = alloc::vec![0u8; ((last - first) * bs) as usize];
    dev.read_blocks(first, &mut tmp)?;

    let skip = (offset - first * bs) as usize;
    out.copy_from_slice(&tmp[skip..skip + out.len()]);
    Ok(())
}
