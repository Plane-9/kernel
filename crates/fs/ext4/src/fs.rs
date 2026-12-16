use alloc::{collections::VecDeque, sync::Arc, vec, vec::Vec};
use block::BlockDevice;

use crate::{
    FileKind,
    bytes::read_bytes,
    dir::{self, DirEntry},
    error::{Ext4Error, Result},
    extent,
    group_desc::GroupDesc,
    inode::Inode,
    superblock::{SUPERBLOCK_OFFSET, SUPERBLOCK_SIZE, Superblock},
};

pub const ROOT_INODE: u32 = 2;

const MAX_IO: u64 = 64 * 1024;
const MAX_DIR_SIZE: u64 = 16 << 20;
const MAX_SYMLINKS: u32 = 40;

pub struct Ext4 {
    dev: Arc<dyn BlockDevice>,
    sb: Superblock,
    groups: Vec<GroupDesc>,
}

fn components(path: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    path.split(|&b| b == b'/').filter(|c| !c.is_empty())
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

    pub fn read_dir(&self, inode: &Inode) -> Result<Vec<DirEntry>> {
        if inode.kind() != FileKind::Directory {
            return Err(Ext4Error::NotADirectory);
        }
        let bs = self.sb.block_size as u64;
        if inode.size > MAX_DIR_SIZE || inode.size % bs != 0 {
            return Err(Ext4Error::Corrupt("bad directory size"));
        }

        let mut block = vec![0u8; bs as usize];
        let mut entries = Vec::new();
        for offset in (0..inode.size).step_by(bs as usize) {
            if self.read_at(inode, offset, &mut block)? != block.len() {
                return Err(Ext4Error::Corrupt("short directory read"));
            }
            dir::parse_block(&block, &mut entries)?;
        }
        Ok(entries)
    }

    pub fn read_link(&self, inode: &Inode) -> Result<Vec<u8>> {
        if inode.kind() != FileKind::Symlink || inode.size == 0 || inode.size > 4096 {
            return Err(Ext4Error::Corrupt("bad symlink"));
        }
        let len = inode.size as usize;
        // Short targets are stored in the inode itself.
        if !inode.uses_extents() && len < 60 {
            return Ok(inode.block[..len].to_vec());
        }
        let mut target = vec![0u8; len];
        if self.read_at(inode, 0, &mut target)? != len {
            return Err(Ext4Error::Corrupt("short symlink read"));
        }
        Ok(target)
    }

    /// Resolves a path from the root of this filesystem, following symlinks.
    pub fn resolve(&self, path: &[u8]) -> Result<(u32, Inode)> {
        let mut pending: VecDeque<Vec<u8>> = components(path).map(Vec::from).collect();
        let mut ino = ROOT_INODE;
        let mut inode = self.read_inode(ino)?;
        let mut links = 0;

        while let Some(name) = pending.pop_front() {
            let child = self
                .read_dir(&inode)?
                .into_iter()
                .find(|e| e.name == name)
                .ok_or(Ext4Error::NotFound)?
                .inode;
            let child_inode = self.read_inode(child)?;

            if child_inode.kind() == FileKind::Symlink {
                links += 1;
                if links > MAX_SYMLINKS {
                    return Err(Ext4Error::TooManySymlinks);
                }
                let target = self.read_link(&child_inode)?;
                if target.starts_with(b"/") {
                    ino = ROOT_INODE;
                    inode = self.read_inode(ino)?;
                }
                for part in components(&target).rev() {
                    pending.push_front(part.to_vec());
                }
                continue;
            }

            ino = child;
            inode = child_inode;
        }
        Ok((ino, inode))
    }

    pub fn superblock(&self) -> &Superblock {
        &self.sb
    }
}
