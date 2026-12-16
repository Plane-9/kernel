use alloc::vec::Vec;

use crate::{
    Ext4Error, Result,
    bytes::{u16_at, u32_at},
};

const MAGIC: u16 = 0xF30A;
const ENTRY: usize = 12; // the header is also 12 bytes
const MAX_DEPTH: u16 = 5;
const MAX_INIT_LEN: u16 = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub phys: Option<u64>,
    pub len: u64,
}

pub(crate) fn lookup(
    root: &[u8],
    block_size: usize,
    logical: u64,
    mut read_block: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<Run> {
    // Logical block numbers are 32-bit.
    let mut limit: u64 = 1 << 32;
    if logical >= limit {
        return Err(Ext4Error::Corrupt("logical block out of range"));
    }

    let mut node = Vec::from(root);
    let mut expected_depth = None;

    loop {
        if node.len() < ENTRY || u16_at(&node, 0) != MAGIC {
            return Err(Ext4Error::Corrupt("bad extent header"));
        }
        let count = u16_at(&node, 2) as usize;
        let depth = u16_at(&node, 6);
        if (count + 1) * ENTRY > node.len() {
            return Err(Ext4Error::Corrupt("too many extent entries"));
        }
        if depth > MAX_DEPTH || expected_depth.is_some_and(|d| d != depth) {
            return Err(Ext4Error::Corrupt("bad extent depth"));
        }

        // Entries are sorted. Find the first one starting after `logical`.
        let after = (0..count)
            .find(|&i| u32_at(&node, (i + 1) * ENTRY) as u64 > logical)
            .unwrap_or(count);
        // It bounds how far a hole can extend, even across subtrees.
        if after < count {
            limit = limit.min(u32_at(&node, (after + 1) * ENTRY) as u64);
        }
        let hole = Run { phys: None, len: limit - logical };
        if after == 0 {
            return Ok(hole);
        }
        let e = &node[after * ENTRY..(after + 1) * ENTRY];

        if depth == 0 {
            let raw_len = u16_at(e, 4);
            let unwritten = raw_len > MAX_INIT_LEN;
            let len = if unwritten { raw_len - MAX_INIT_LEN } else { raw_len } as u64;
            let skip = logical - u32_at(e, 0) as u64;
            if skip >= len {
                return Ok(hole);
            }
            let start = (u16_at(e, 6) as u64) << 32 | u32_at(e, 8) as u64;
            return Ok(Run {
                phys: (!unwritten).then_some(start + skip),
                len: len - skip,
            });
        }

        let child = u32_at(e, 4) as u64 | (u16_at(e, 8) as u64) << 32;
        expected_depth = Some(depth - 1);
        node.resize(block_size, 0);
        read_block(child, &mut node)?;
    }
}