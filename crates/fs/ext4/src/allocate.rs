use crate::{
    Ext4,
    error::{Ext4Error, Result},
    group::{
        self, BG_BLOCK_UNINIT, BG_INODE_UNINIT, FREE_BLOCKS, FREE_INODES, ITABLE_UNUSED, USED_DIRS,
    },
    transaction::Transaction,
};

/// The first clear bit in `from..to`, then in `0..from`, that `skip` doesn't reject.
fn find_zero(bitmap: &[u8], from: usize, to: usize, skip: impl Fn(usize) -> bool) -> Option<usize> {
    let scan = |lo: usize, hi: usize| {
        let mut b = lo;
        while b < hi {
            if b % 8 == 0 && b + 8 <= hi && bitmap[b / 8] == 0xFF {
                b += 8;
                continue;
            }
            if bitmap[b / 8] & (1 << (b % 8)) == 0 && !skip(b) {
                return Some(b);
            }
            b += 1;
        }
        None
    };
    scan(from.min(to), to).or_else(|| scan(0, from.min(to)))
}

impl Ext4 {
    fn desc_mut<'a>(&self, tx: &'a mut Transaction, g: u64) -> Result<&'a mut [u8]> {
        let (block, off) = self.desc_pos(g);
        let ds = self.sb.desc_size as usize;
        Ok(&mut tx.block_mut(self, block)?[off..off + ds])
    }

    fn desc_copy(&self, tx: &Transaction, g: u64) -> Result<alloc::vec::Vec<u8>> {
        let (block, off) = self.desc_pos(g);
        let mut buf = alloc::vec![0u8; self.sb.block_size as usize];
        tx.read(self, block, &mut buf)?;
        Ok(buf[off..off + self.sb.desc_size as usize].to_vec())
    }

    /// Gives a group with `BLOCK_UNINIT` a real block bitmap.
    fn init_block_bitmap(&self, tx: &mut Transaction, g: u64) -> Result<()> {
        if group::flags(&self.desc_copy(tx, g)?) & BG_BLOCK_UNINIT == 0 {
            return Ok(());
        }
        let bitmap = tx.new_block(self, self.groups[g as usize].block_bitmap);
        group::init_block_bitmap(&self.sb, &self.groups, g, bitmap);
        group::clear_flag(self.desc_mut(tx, g)?, BG_BLOCK_UNINIT);
        tx.groups.insert(g);
        Ok(())
    }

    /// Allocates a block, as close after `goal` as possible.
    pub(crate) fn alloc_block(&self, tx: &mut Transaction, goal: u64) -> Result<u64> {
        let first = self.sb.first_data_block as u64;
        let bpg = self.sb.blocks_per_group as u64;
        let goal = goal.clamp(first, self.sb.blocks_count - 1) - first;
        let count = self.groups.len() as u64;

        for i in 0..count {
            let g = (goal / bpg + i) % count;
            if group::get(&self.desc_copy(tx, g)?, FREE_BLOCKS) == 0 {
                continue;
            }
            self.init_block_bitmap(tx, g)?;

            let start = self.sb.group_first_block(g);
            let len = self.sb.group_len(g) as usize;
            let hint = if i == 0 { (goal % bpg) as usize } else { 0 };
            let mut bitmap = alloc::vec![0u8; self.sb.block_size as usize];
            tx.read(self, self.groups[g as usize].block_bitmap, &mut bitmap)?;
            let Some(bit) = find_zero(&bitmap, hint, len, |b| tx.was_freed(start + b as u64))
            else {
                continue;
            };

            tx.block_mut(self, self.groups[g as usize].block_bitmap)?[bit / 8] |= 1 << (bit % 8);
            group::add(self.desc_mut(tx, g)?, FREE_BLOCKS, -1)?;
            tx.groups.insert(g);
            tx.free_blocks -= 1;
            return Ok(start + bit as u64);
        }
        Err(Ext4Error::NoSpace)
    }

    pub(crate) fn free_blocks(&self, tx: &mut Transaction, start: u64, count: u64) -> Result<()> {
        let first = self.sb.first_data_block as u64;
        let bpg = self.sb.blocks_per_group as u64;
        if start < first || start + count > self.sb.blocks_count {
            return Err(Ext4Error::Corrupt("freeing a block outside the filesystem"));
        }
        let mut block = start;
        while block < start + count {
            let g = (block - first) / bpg;
            let end = (start + count).min(self.sb.group_first_block(g + 1));
            let bitmap = tx.block_mut(self, self.groups[g as usize].block_bitmap)?;
            for b in block..end {
                let bit = ((b - first) % bpg) as usize;
                if bitmap[bit / 8] & (1 << (bit % 8)) == 0 {
                    return Err(Ext4Error::Corrupt("freeing a free block"));
                }
                bitmap[bit / 8] &= !(1 << (bit % 8));
            }
            group::add(self.desc_mut(tx, g)?, FREE_BLOCKS, (end - block) as i32)?;
            tx.groups.insert(g);
            block = end;
        }
        tx.freed.push((start, count));
        tx.free_blocks += count as i64;
        Ok(())
    }

    /// Allocates an inode, preferring group `near`.
    pub(crate) fn alloc_inode(&self, tx: &mut Transaction, near: u64, dir: bool) -> Result<u32> {
        let ipg = self.sb.inodes_per_group as usize;
        let count = self.groups.len() as u64;
        for i in 0..count {
            let g = (near + i) % count;
            let d = self.desc_copy(tx, g)?;
            if group::get(&d, FREE_INODES) == 0 {
                continue;
            }
            let ib = self.groups[g as usize].inode_bitmap;
            if group::flags(&d) & BG_INODE_UNINIT != 0 {
                group::init_inode_bitmap(&self.sb, tx.new_block(self, ib));
                group::clear_flag(self.desc_mut(tx, g)?, BG_INODE_UNINIT);
                tx.groups.insert(g);
            }
            self.init_block_bitmap(tx, g)?;

            let base = g as usize * ipg;
            let reserved = self.sb.first_ino as usize - 1;
            let mut bitmap = alloc::vec![0u8; self.sb.block_size as usize];
            tx.read(self, ib, &mut bitmap)?;
            let Some(bit) = find_zero(&bitmap, 0, ipg, |b| base + b < reserved) else {
                continue;
            };

            tx.block_mut(self, ib)?[bit / 8] |= 1 << (bit % 8);
            let group_csum = self.sb.group_csum();
            let d = self.desc_mut(tx, g)?;
            group::add(d, FREE_INODES, -1)?;
            if dir {
                group::add(d, USED_DIRS, 1)?;
            }
            if group_csum && bit >= ipg - group::get(d, ITABLE_UNUSED) as usize {
                group::set(d, ITABLE_UNUSED, (ipg - bit - 1) as u32);
            }
            tx.groups.insert(g);
            tx.free_inodes -= 1;
            return Ok((base + bit + 1) as u32);
        }
        Err(Ext4Error::NoSpace)
    }

    pub(crate) fn free_inode(&self, tx: &mut Transaction, ino: u32, dir: bool) -> Result<()> {
        let ipg = self.sb.inodes_per_group;
        let g = ((ino - 1) / ipg) as u64;
        let bit = ((ino - 1) % ipg) as usize;
        let bitmap = tx.block_mut(self, self.groups[g as usize].inode_bitmap)?;
        if bitmap[bit / 8] & (1 << (bit % 8)) == 0 {
            return Err(Ext4Error::Corrupt("freeing a free inode"));
        }
        bitmap[bit / 8] &= !(1 << (bit % 8));
        let d = self.desc_mut(tx, g)?;
        group::add(d, FREE_INODES, 1)?;
        if dir {
            group::add(d, USED_DIRS, -1)?;
        }
        tx.groups.insert(g);
        tx.free_inodes += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::find_zero;

    #[test]
    fn finds_after_hint_then_wraps() {
        let bitmap = [0xFF, 0b1110_1111, 0xFF, 0b0111_1111];
        assert_eq!(find_zero(&bitmap, 0, 32, |_| false), Some(12));
        assert_eq!(find_zero(&bitmap, 13, 32, |_| false), Some(31));
        assert_eq!(find_zero(&bitmap, 13, 30, |_| false), Some(12));
        assert_eq!(find_zero(&bitmap, 0, 32, |b| b == 12), Some(31));
    }
}
