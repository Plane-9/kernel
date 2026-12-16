use alloc::{sync::Arc, vec, vec::Vec};
use block::BlockDevice;

use crate::{
    bytes::read_bytes,
    error::{Ext4Error, Result},
    extent,
    group_desc::GroupDesc,
    inode::Inode,
    superblock::{SUPERBLOCK_OFFSET, SUPERBLOCK_SIZE, Superblock},
};

pub const ROOT_INODE: u32 = 2;
const MAX_IO: u64 = 64 * 1024;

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

    fn read_from_block(&self, block: u64, skip: u64, out: &mut [u8]) -> Result<()> {
        let bs = self.sb.block_size as u64;
        let off = block
            .checked_mul(bs)
            .and_then(|o| o.checked_add(skip))
            .ok_or(Ext4Error::Corrupt("block offset overflows"))?;
        let fs_end = self.sb.blocks_count.saturating_mul(bs);
        if off
            .checked_add(out.len() as u64)
            .is_none_or(|end| end > fs_end)
        {
            return Err(Ext4Error::Corrupt("block beyond filesystem"));
        }
        read_bytes(&*self.dev, off, out)
    }

    /// Returns the number of bytes read
    pub fn read_at(&self, inode: &Inode, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if inode.is_inline() || !inode.uses_extents() {
            return Err(Ext4Error::UnsupportedInode(inode.flags));
        }
        if offset >= inode.size {
            return Ok(0);
        }

        let bs = self.sb.block_size as u64;
        let total = (inode.size - offset).min(buf.len() as u64) as usize;
        let mut done = 0;

        while done < total {
            let pos = offset + done as u64;
            let run = extent::lookup(&inode.block, bs as usize, pos / bs, |b, out| {
                self.read_from_block(b, 0, out)
            })?;
            let skip = pos % bs;
            let n = (run.len * bs - skip).min((total - done) as u64).min(MAX_IO) as usize;
            if n == 0 {
                return Err(Ext4Error::Corrupt("empty extent run"));
            }

            let out = &mut buf[done..done + n];
            match run.phys {
                Some(block) => self.read_from_block(block, skip, out)?,
                None => out.fill(0),
            }
            done += n;
        }
        Ok(done)
    }

    pub fn superblock(&self) -> &Superblock {
        &self.sb
    }
}
