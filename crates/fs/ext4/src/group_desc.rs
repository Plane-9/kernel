use crate::{Ext4Error, Result, bytes::u32_at};

pub struct GroupDesc {
    pub inode_table: u64,
}

impl GroupDesc {
    pub fn parse(raw: &[u8], desc_size: u16) -> Result<Self> {
        if raw.len() < desc_size as usize {
            return Err(Ext4Error::Corrupt("short group descriptor"));
        }

        let lo = u32_at(raw, 0x08) as u64;
        let hi = if desc_size >= 64 {
            u32_at(raw, 0x28) as u64
        } else {
            0
        };
        Ok(Self {
            inode_table: lo | (hi << 32),
        })
    }
}
