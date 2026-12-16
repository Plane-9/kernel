use alloc::{sync::Arc, vec, vec::Vec};
use block::BlockDevice;

use crate::{
    bytes::read_bytes,
    error::{Ext4Error, Result},
    group_desc::GroupDesc,
    inode::Inode,
    superblock::{SUPERBLOCK_OFFSET, SUPERBLOCK_SIZE, Superblock},
};

pub const ROOT_INODE: u32 = 2;

pub struct Ext4 {
    dev: Arc<dyn BlockDevice>,
    sb: Superblock,
    groups: Vec<GroupDesc>,
}

impl Ext4 {
    pub fn mount(dev: Arc<dyn BlockDevice>) -> Result<Self> {
        let mut raw = vec![0u8; SUPERBLOCK_SIZE];
        read_bytes(&*dev, SUPERBLOCK_OFFSET, &mut raw)?;
        let sb = Superblock::parse(&raw)?;
        if sb.needs_recovery() {
            return Err(Ext4Error::Unsupported(sb.incompat));
        }

        let count = sb.group_count();
        if count == 0 || count > 1 << 20 {
            return Err(Ext4Error::Corrupt("implausible group count"));
        }

        let gdt_off = (sb.first_data_block as u64 + 1) * sb.block_size as u64;
        let mut raw = vec![0u8; count as usize * sb.desc_size as usize];
        read_bytes(&*dev, gdt_off, &mut raw)?;
        let groups = raw
            .chunks(sb.desc_size as usize)
            .map(|c| GroupDesc::parse(c, sb.desc_size))
            .collect::<Result<Vec<_>>>()?;

        Ok(Self { dev, sb, groups })
    }

    pub fn read_inode(&self, ino: u32) -> Result<Inode> {
        if ino == 0 || ino > self.sb.inodes_count {
            return Err(Ext4Error::Corrupt("inode number out of range"));
        }
        let idx = ino - 1;
        let group = (idx / self.sb.inodes_per_group) as usize;
        let slot = (idx % self.sb.inodes_per_group) as u64;
        let gd = self
            .groups
            .get(group)
            .ok_or(Ext4Error::Corrupt("inode group out of range"))?;

        let off = gd.inode_table * self.sb.block_size as u64 + slot * self.sb.inode_size as u64;
        let mut raw = vec![0u8; self.sb.inode_size as usize];
        read_bytes(&*self.dev, off, &mut raw)?;
        Inode::parse(&raw)
    }

    pub fn superblock(&self) -> &Superblock {
        &self.sb
    }
}
