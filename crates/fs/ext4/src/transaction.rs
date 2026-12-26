use alloc::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    vec,
    vec::Vec,
};

use crate::{Ext4, error::Result};

/// The metadata one operation changes, written to disk all at once on commit.
#[derive(Default)]
pub(crate) struct Transaction {
    pub blocks: BTreeMap<u64, Vec<u8>>,
    /// Blocks freed here stay unused until the commit is durable.
    pub freed: Vec<(u64, u64)>,
    pub groups: BTreeSet<u64>,
    pub free_blocks: i64,
    pub free_inodes: i64,
    /// The inode this adds to the orphan list, if any.
    pub orphan: Option<u32>,
}

impl Transaction {
    /// Copies a block as this transaction sees it, without claiming it.
    pub fn read(&self, fs: &Ext4, block: u64, out: &mut [u8]) -> Result<()> {
        match self.blocks.get(&block) {
            Some(data) => {
                out.copy_from_slice(data);
                Ok(())
            }
            None => fs.read_block(block, out),
        }
    }

    pub fn block_mut(&mut self, fs: &Ext4, block: u64) -> Result<&mut [u8]> {
        match self.blocks.entry(block) {
            Entry::Occupied(e) => Ok(e.into_mut()),
            Entry::Vacant(e) => {
                let mut data = vec![0u8; fs.sb.block_size as usize];
                fs.read_block(block, &mut data)?;
                Ok(e.insert(data))
            }
        }
    }

    /// A block whose old contents don't matter, zeroed.
    pub fn new_block(&mut self, fs: &Ext4, block: u64) -> &mut [u8] {
        let data = self
            .blocks
            .entry(block)
            .or_insert_with(|| vec![0u8; fs.sb.block_size as usize]);
        data.fill(0);
        data
    }

    pub fn was_freed(&self, block: u64) -> bool {
        self.freed
            .iter()
            .any(|&(start, len)| (start..start + len).contains(&block))
    }
}
