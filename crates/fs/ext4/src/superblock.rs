use crate::{
    bytes::{u16_at, u32_at},
    error::{Ext4Error, Result},
    features::{INCOMPAT_64BIT, INCOMPAT_RECOVER, SUPPORTED_INCOMPAT},
};

pub const SUPERBLOCK_OFFSET: u64 = 1024;
pub const SUPERBLOCK_SIZE: usize = 1024;
const MAGIC: u16 = 0xEF53;

#[derive(Debug, Clone)]
pub struct Superblock {
    pub inodes_count: u32,
    pub blocks_count: u64,
    pub first_data_block: u32,
    pub block_size: u32,
    pub blocks_per_group: u32,
    pub inodes_per_group: u32,
    pub inode_size: u16,
    pub desc_size: u16,
    pub incompat: u32,
    pub ro_compat: u32,
}

impl Superblock {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() < SUPERBLOCK_SIZE {
            return Err(Ext4Error::Corrupt("short superblock"));
        }
        if u16_at(raw, 0x38) != MAGIC {
            return Err(Ext4Error::BadMagic);
        }

        let log_block_size = u32_at(raw, 0x18);
        if log_block_size > 6 {
            return Err(Ext4Error::Corrupt("block size out of range"));
        }

        let incompat = u32_at(raw, 0x60);
        let unsupported = incompat & !SUPPORTED_INCOMPAT & !INCOMPAT_RECOVER;
        if unsupported != 0 {
            return Err(Ext4Error::Unsupported(unsupported));
        }

        let wide = incompat & INCOMPAT_64BIT != 0;
        let blocks_lo = u32_at(raw, 0x4) as u64;
        let blocks_hi = if wide { u32_at(raw, 0x150) as u64 } else { 0 };

        let rev = u32_at(raw, 0x4C);
        let inode_size = if rev == 0 { 128 } else { u16_at(raw, 0x58) };
        let desc_size = if wide { u16_at(raw, 0xFE) } else { 32 };

        let sb = Self {
            inodes_count: u32_at(raw, 0x0),
            blocks_count: blocks_lo | (blocks_hi << 32),
            first_data_block: u32_at(raw, 0x14),
            block_size: 1024 << log_block_size,
            blocks_per_group: u32_at(raw, 0x20),
            inodes_per_group: u32_at(raw, 0x28),
            inode_size,
            desc_size,
            incompat,
            ro_compat: u32_at(raw, 0x64),
        };
        if sb.blocks_per_group == 0 || sb.inodes_per_group == 0 || sb.inode_size < 128 {
            return Err(Ext4Error::Corrupt("zero or tiny geometry field"));
        }
        if wide && sb.desc_size < 64 {
            return Err(Ext4Error::Corrupt("tiny group descriptor"));
        }
        Ok(sb)
    }

    pub fn needs_recovery(&self) -> bool {
        self.incompat & INCOMPAT_RECOVER != 0
    }
    pub fn group_count(&self) -> u64 {
        (self.blocks_count - self.first_data_block as u64).div_ceil(self.blocks_per_group as u64)
    }
}

#[cfg(test)]
mod tests {
    use crate::{error::Ext4Error, features::SUPPORTED_INCOMPAT, superblock::{MAGIC, Superblock}};

    fn valid_superblock() -> [u8; 1024] {
        let mut raw = [0u8; 1024];
        raw[0x38..0x3A].copy_from_slice(&MAGIC.to_le_bytes());
        raw[0x18..0x1C].copy_from_slice(&0u32.to_le_bytes()); // log_block_size
        raw[0x60..0x64].copy_from_slice(&SUPPORTED_INCOMPAT.to_le_bytes());
        raw[0x4..0x8].copy_from_slice(&1u32.to_le_bytes()); // blocks_lo
        raw[0x150..0x154].copy_from_slice(&0u32.to_le_bytes()); // blocks_hi
        raw[0x4C..0x50].copy_from_slice(&1u32.to_le_bytes()); // rev
        raw[0x58..0x5A].copy_from_slice(&128u16.to_le_bytes()); // inode_size
        raw[0xFE..0x100].copy_from_slice(&32u16.to_le_bytes()); // desc_size
        raw[0x20..0x24].copy_from_slice(&1u32.to_le_bytes()); // blocks_per_group
        raw[0x28..0x2C].copy_from_slice(&1u32.to_le_bytes()); // inodes_per_group
        raw
    }

    #[test]
    fn rejects_bad_magic() {
        assert_eq!(
            Superblock::parse(&[0u8; 1024]).unwrap_err(),
            Ext4Error::BadMagic
        );
    }

    #[test]
    fn rejects_unknown_incompat_bit() {
        let mut raw = valid_superblock(); // helper: hand-built 1024-byte array
        raw[0x60..0x64].copy_from_slice(&0x1u32.to_le_bytes()); // COMPRESSION
        assert!(matches!(
            Superblock::parse(&raw),
            Err(Ext4Error::Unsupported(_))
        ));
    }
}
