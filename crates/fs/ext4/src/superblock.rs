use crate::{
    bytes::{put_u32, u16_at, u32_at},
    csum::crc32c,
    error::{Ext4Error, Result},
    features::*,
};

pub const SUPERBLOCK_OFFSET: u64 = 1024;
pub const SUPERBLOCK_SIZE: usize = 1024;
const MAGIC: u16 = 0xEF53;

pub(crate) const SB_FREE_BLOCKS: usize = 0x0C;
pub(crate) const SB_FREE_BLOCKS_HI: usize = 0x158;
pub(crate) const SB_FREE_INODES: usize = 0x10;
pub(crate) const SB_WTIME: usize = 0x30;
pub(crate) const SB_INCOMPAT: usize = 0x60;
pub(crate) const SB_LAST_ORPHAN: usize = 0xE8;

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
    pub reserved_gdt: u16,
    pub first_ino: u32,
    pub want_extra_isize: u16,
    pub compat: u32,
    pub incompat: u32,
    pub ro_compat: u32,
    pub uuid: [u8; 16],
    pub journal_inum: u32,
    pub backup_bgs: [u32; 2],
    /// Seed of every metadata checksum, when `metadata_csum` is on.
    pub csum_seed: Option<u32>,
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

        let incompat = u32_at(raw, SB_INCOMPAT);
        if incompat & !READ_INCOMPAT != 0 {
            return Err(Ext4Error::Unsupported("incompatible feature"));
        }
        let ro_compat = u32_at(raw, 0x64);
        let wide = incompat & INCOMPAT_64BIT != 0;
        let rev = u32_at(raw, 0x4C);
        let mut uuid = [0u8; 16];
        uuid.copy_from_slice(&raw[0x68..0x78]);

        let csum_seed = if ro_compat & RO_COMPAT_METADATA_CSUM != 0 {
            if raw[0x175] != 1 {
                return Err(Ext4Error::Unsupported("checksum algorithm"));
            }
            if crc32c(!0, &raw[..0x3FC]) != u32_at(raw, 0x3FC) {
                return Err(Ext4Error::Corrupt("bad superblock checksum"));
            }
            Some(if incompat & INCOMPAT_CSUM_SEED != 0 {
                u32_at(raw, 0x270)
            } else {
                crc32c(!0, &uuid)
            })
        } else {
            None
        };

        let sb = Self {
            inodes_count: u32_at(raw, 0x0),
            blocks_count: u32_at(raw, 0x4) as u64
                | if wide {
                    (u32_at(raw, 0x150) as u64) << 32
                } else {
                    0
                },
            first_data_block: u32_at(raw, 0x14),
            block_size: 1024 << log_block_size,
            blocks_per_group: u32_at(raw, 0x20),
            inodes_per_group: u32_at(raw, 0x28),
            inode_size: if rev == 0 { 128 } else { u16_at(raw, 0x58) },
            desc_size: if wide { u16_at(raw, 0xFE) } else { 32 },
            reserved_gdt: u16_at(raw, 0xCE),
            first_ino: if rev == 0 { 11 } else { u32_at(raw, 0x54) },
            want_extra_isize: u16_at(raw, 0x15E),
            compat: u32_at(raw, 0x5C),
            incompat,
            ro_compat,
            uuid,
            journal_inum: u32_at(raw, 0xE0),
            backup_bgs: [u32_at(raw, 0x24C), u32_at(raw, 0x250)],
            csum_seed,
        };

        let bits = sb.block_size * 8;
        if sb.blocks_per_group == 0 || sb.blocks_per_group > bits {
            return Err(Ext4Error::Corrupt("bad blocks per group"));
        }
        if sb.inodes_per_group == 0 || sb.inodes_per_group > bits {
            return Err(Ext4Error::Corrupt("bad inodes per group"));
        }
        if sb.inode_size < 128
            || !sb.inode_size.is_power_of_two()
            || sb.inode_size as u32 > sb.block_size
        {
            return Err(Ext4Error::Corrupt("bad inode size"));
        }
        if wide && (sb.desc_size < 64 || !sb.desc_size.is_power_of_two() || sb.desc_size > 1024) {
            return Err(Ext4Error::Corrupt("bad descriptor size"));
        }
        if sb.blocks_count <= sb.first_data_block as u64 {
            return Err(Ext4Error::Corrupt("bad block count"));
        }
        if sb.group_count() > 1 << 20
            || sb.inodes_count as u64 > sb.group_count() * sb.inodes_per_group as u64
        {
            return Err(Ext4Error::Corrupt("implausible group count"));
        }
        if sb.first_ino <= 2 || sb.first_ino > sb.inodes_count {
            return Err(Ext4Error::Corrupt("bad first inode"));
        }
        Ok(sb)
    }

    pub fn group_count(&self) -> u64 {
        (self.blocks_count - self.first_data_block as u64).div_ceil(self.blocks_per_group as u64)
    }

    pub fn needs_recovery(&self) -> bool {
        self.incompat & INCOMPAT_RECOVER != 0
    }

    pub fn has_journal(&self) -> bool {
        self.compat & COMPAT_HAS_JOURNAL != 0
    }

    pub(crate) fn wide(&self) -> bool {
        self.incompat & INCOMPAT_64BIT != 0
    }

    pub(crate) fn filetype(&self) -> bool {
        self.incompat & INCOMPAT_FILETYPE != 0
    }

    pub(crate) fn metadata_csum(&self) -> bool {
        self.csum_seed.is_some()
    }

    /// Whether group descriptors carry a checksum, of either kind.
    pub(crate) fn group_csum(&self) -> bool {
        self.ro_compat & (RO_COMPAT_GDT_CSUM | RO_COMPAT_METADATA_CSUM) != 0
    }

    pub(crate) fn writable(&self) -> bool {
        self.incompat & !WRITE_INCOMPAT == 0 && self.ro_compat & !WRITE_RO_COMPAT == 0
    }

    pub(crate) fn gdt_blocks(&self) -> u64 {
        (self.group_count() * self.desc_size as u64).div_ceil(self.block_size as u64)
    }

    /// Whether group `g` starts with a superblock backup.
    pub(crate) fn has_super(&self, g: u64) -> bool {
        if g == 0 {
            return true;
        }
        if self.compat & COMPAT_SPARSE_SUPER2 != 0 {
            return self.backup_bgs.contains(&(g as u32));
        }
        if self.ro_compat & RO_COMPAT_SPARSE_SUPER == 0 || g == 1 {
            return true;
        }
        [3u64, 5, 7].iter().any(|&base| {
            let mut n = base;
            while n < g {
                n *= base;
            }
            n == g
        })
    }

    pub(crate) fn group_first_block(&self, g: u64) -> u64 {
        self.first_data_block as u64 + g * self.blocks_per_group as u64
    }

    pub(crate) fn group_len(&self, g: u64) -> u64 {
        (self.blocks_count - self.group_first_block(g)).min(self.blocks_per_group as u64)
    }

    pub(crate) fn extra_isize(&self) -> u16 {
        let room = self.inode_size - 128;
        match self.want_extra_isize {
            n if n >= 32 && n <= room => n,
            _ if room >= 32 => 32,
            _ => 0,
        }
    }

    /// i_blocks counts sectors, or blocks for a `huge_file` inode with the flag.
    pub(crate) fn huge_file(&self) -> bool {
        self.ro_compat & RO_COMPAT_HUGE_FILE != 0
    }

    pub(crate) fn dir_nlink(&self) -> bool {
        self.ro_compat & RO_COMPAT_DIR_NLINK != 0
    }
}

pub(crate) fn seal(raw: &mut [u8]) {
    if u32_at(raw, 0x64) & RO_COMPAT_METADATA_CSUM != 0 {
        let c = crc32c(!0, &raw[..0x3FC]);
        put_u32(raw, 0x3FC, c);
    }
}

#[cfg(test)]
mod tests {
    use super::{MAGIC, Superblock};
    use crate::{error::Ext4Error, features::READ_INCOMPAT};

    fn valid_superblock() -> [u8; 1024] {
        let mut raw = [0u8; 1024];
        raw[0x38..0x3A].copy_from_slice(&MAGIC.to_le_bytes());
        raw[0x0..0x4].copy_from_slice(&16u32.to_le_bytes()); // inodes
        raw[0x4..0x8].copy_from_slice(&64u32.to_le_bytes()); // blocks
        raw[0x14..0x18].copy_from_slice(&1u32.to_le_bytes()); // first data block
        raw[0x20..0x24].copy_from_slice(&8192u32.to_le_bytes());
        raw[0x28..0x2C].copy_from_slice(&16u32.to_le_bytes());
        raw[0x4C..0x50].copy_from_slice(&1u32.to_le_bytes()); // rev
        raw[0x54..0x58].copy_from_slice(&11u32.to_le_bytes()); // first ino
        raw[0x58..0x5A].copy_from_slice(&256u16.to_le_bytes());
        raw
    }

    #[test]
    fn parse_superblock() {
        let sb = Superblock::parse(&valid_superblock()).unwrap();
        assert_eq!(sb.blocks_count, 64);
        assert_eq!(sb.block_size, 1024);
        assert_eq!(sb.inode_size, 256);
        assert_eq!(sb.desc_size, 32);
        assert_eq!(sb.group_count(), 1);
        assert_eq!(sb.extra_isize(), 32);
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
        let mut raw = valid_superblock();
        raw[0x60..0x64].copy_from_slice(&(READ_INCOMPAT | 0x1).to_le_bytes());
        assert!(matches!(
            Superblock::parse(&raw),
            Err(Ext4Error::Unsupported(_))
        ));
    }

    #[test]
    fn sparse_backups() {
        let mut raw = valid_superblock();
        raw[0x64..0x68].copy_from_slice(&1u32.to_le_bytes());
        let sb = Superblock::parse(&raw).unwrap();
        let groups: [u64; 7] = [0, 1, 3, 5, 7, 9, 25];
        assert!(groups.iter().all(|&g| sb.has_super(g)));
        assert!(![2u64, 4, 6, 8, 10, 15].iter().any(|&g| sb.has_super(g)));
    }
}
