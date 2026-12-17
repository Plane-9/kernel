use alloc::vec;

use block::BlockDevice;

use crate::error::{Ext4Error, Result};

pub(crate) fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}

pub(crate) fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

pub(crate) fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn be32_at(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}

pub(crate) fn put_be32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_be_bytes());
}

pub(crate) fn put_be64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_be_bytes());
}

/// Reads bytes at any offset of a device whose sectors may be smaller or larger.
pub(crate) fn read_bytes(dev: &dyn BlockDevice, offset: u64, out: &mut [u8]) -> Result<()> {
    if out.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size() as u64;
    let end = offset
        .checked_add(out.len() as u64)
        .ok_or(Ext4Error::Corrupt("read range overflows"))?;
    if offset.is_multiple_of(bs) && end.is_multiple_of(bs) {
        return Ok(dev.read_blocks(offset / bs, out)?);
    }

    let first = offset / bs;
    let last = end.div_ceil(bs);
    let mut tmp = vec![0u8; ((last - first) * bs) as usize];
    dev.read_blocks(first, &mut tmp)?;

    let skip = (offset - first * bs) as usize;
    out.copy_from_slice(&tmp[skip..skip + out.len()]);
    Ok(())
}

/// Writes bytes at any offset, preserving the rest of the sectors they touch.
pub(crate) fn write_bytes(dev: &dyn BlockDevice, offset: u64, data: &[u8]) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let bs = dev.block_size() as u64;
    let end = offset
        .checked_add(data.len() as u64)
        .ok_or(Ext4Error::Corrupt("write range overflows"))?;
    if offset.is_multiple_of(bs) && end.is_multiple_of(bs) {
        return Ok(dev.write_blocks(offset / bs, data)?);
    }

    let first = offset / bs;
    let last = end.div_ceil(bs);
    let skip = (offset - first * bs) as usize;
    let mut tmp = vec![0u8; ((last - first) * bs) as usize];
    dev.read_blocks(first, &mut tmp)?;
    tmp[skip..skip + data.len()].copy_from_slice(data);
    dev.write_blocks(first, &tmp)?;
    Ok(())
}
