use alloc::vec::Vec;

use crate::{
    bytes::{put_u16, put_u32, u16_at, u32_at},
    error::{Ext4Error, Result},
};

const MAGIC: u16 = 0xF30A;
const ENTRY: usize = 12; // the header is also 12 bytes
pub(crate) const MAX_DEPTH: u16 = 5;
pub(crate) const ROOT_ENTRIES: usize = 4;
const MAX_INIT_LEN: u32 = 32768;
const MAX_UNWRITTEN_LEN: u32 = 32767;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub phys: Option<u64>,
    pub len: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Extent {
    pub logical: u32,
    pub len: u32,
    pub phys: u64,
    pub unwritten: bool,
}

impl Extent {
    fn end(&self) -> u64 {
        self.logical as u64 + self.len as u64
    }

    fn max_len(&self) -> u32 {
        if self.unwritten {
            MAX_UNWRITTEN_LEN
        } else {
            MAX_INIT_LEN
        }
    }

    fn parse(e: &[u8]) -> Self {
        let raw_len = u16_at(e, 4) as u32;
        let unwritten = raw_len > MAX_INIT_LEN;
        Self {
            logical: u32_at(e, 0),
            len: if unwritten {
                raw_len - MAX_INIT_LEN
            } else {
                raw_len
            },
            phys: (u16_at(e, 6) as u64) << 32 | u32_at(e, 8) as u64,
            unwritten,
        }
    }

    fn encode(&self, e: &mut [u8]) {
        let raw_len = if self.unwritten {
            self.len + MAX_INIT_LEN
        } else {
            self.len
        };
        put_u32(e, 0, self.logical);
        put_u16(e, 4, raw_len as u16);
        put_u16(e, 6, (self.phys >> 32) as u16);
        put_u32(e, 8, self.phys as u32);
    }
}

struct Header {
    count: usize,
    depth: u16,
}

fn header(node: &[u8]) -> Result<Header> {
    if node.len() < ENTRY || u16_at(node, 0) != MAGIC {
        return Err(Ext4Error::Corrupt("bad extent header"));
    }
    let count = u16_at(node, 2) as usize;
    let max = u16_at(node, 4) as usize;
    if count > max || (max + 1) * ENTRY > node.len() {
        return Err(Ext4Error::Corrupt("too many extent entries"));
    }
    let depth = u16_at(node, 6);
    if depth > MAX_DEPTH {
        return Err(Ext4Error::Corrupt("bad extent depth"));
    }
    Ok(Header { count, depth })
}

fn index_child(e: &[u8]) -> u64 {
    u32_at(e, 4) as u64 | (u16_at(e, 8) as u64) << 32
}

/// Maps `logical` to the run of blocks starting there; unwritten blocks are a hole.
pub(crate) fn lookup(
    root: &[u8],
    block_size: usize,
    logical: u64,
    mut read_block: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<Run> {
    let mut limit: u64 = 1 << 32;
    if logical >= limit {
        return Err(Ext4Error::Corrupt("logical block out of range"));
    }

    let mut node = Vec::from(root);
    let mut expected_depth = None;

    loop {
        let h = header(&node)?;
        if expected_depth.is_some_and(|d| d != h.depth) {
            return Err(Ext4Error::Corrupt("bad extent depth"));
        }

        let after = (0..h.count)
            .find(|&i| u32_at(&node, (i + 1) * ENTRY) as u64 > logical)
            .unwrap_or(h.count);
        // The next entry bounds how far a hole can extend, even across subtrees.
        if after < h.count {
            limit = limit.min(u32_at(&node, (after + 1) * ENTRY) as u64);
        }
        let hole = Run {
            phys: None,
            len: limit - logical,
        };
        if after == 0 {
            return Ok(hole);
        }
        let e = &node[after * ENTRY..(after + 1) * ENTRY];

        if h.depth == 0 {
            let ext = Extent::parse(e);
            let skip = logical - ext.logical as u64;
            if skip >= ext.len as u64 {
                return Ok(hole);
            }
            return Ok(Run {
                phys: (!ext.unwritten).then_some(ext.phys + skip),
                len: ext.len as u64 - skip,
            });
        }

        let child = index_child(e);
        expected_depth = Some(h.depth - 1);
        node.resize(block_size, 0);
        read_block(child, &mut node)?;
    }
}

/// Every extent of a tree, in order, and the blocks holding its nodes.
pub(crate) fn collect(
    root: &[u8],
    block_size: usize,
    mut read_block: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<(Vec<Extent>, Vec<u64>)> {
    let mut extents = Vec::new();
    let mut nodes = Vec::new();
    let mut stack = Vec::from([(Vec::from(root), None::<u16>)]);

    while let Some((node, expected)) = stack.pop() {
        let h = header(&node)?;
        if expected.is_some_and(|d| d != h.depth) {
            return Err(Ext4Error::Corrupt("bad extent depth"));
        }
        let entries = (1..=h.count).map(|i| &node[i * ENTRY..(i + 1) * ENTRY]);
        if h.depth == 0 {
            for e in entries {
                let ext = Extent::parse(e);
                if extents
                    .last()
                    .is_some_and(|p: &Extent| p.end() > ext.logical as u64)
                {
                    return Err(Ext4Error::Corrupt("overlapping extents"));
                }
                if ext.len == 0 {
                    return Err(Ext4Error::Corrupt("empty extent"));
                }
                extents.push(ext);
            }
            continue;
        }
        // Pushed in reverse so the leftmost child is visited first.
        for e in entries.rev() {
            let child = index_child(e);
            if nodes.contains(&child) || nodes.len() > 1 << 20 {
                return Err(Ext4Error::Corrupt("extent tree loop"));
            }
            nodes.push(child);
            let mut buf = alloc::vec![0u8; block_size];
            read_block(child, &mut buf)?;
            stack.push((buf, Some(h.depth - 1)));
        }
    }
    Ok((extents, nodes))
}

/// The physical block of `logical`, and whether it is unwritten.
pub(crate) fn find(list: &[Extent], logical: u32) -> Option<(u64, bool)> {
    let i = list
        .partition_point(|e| e.logical <= logical)
        .checked_sub(1)?;
    let e = &list[i];
    (logical < e.logical + e.len).then(|| (e.phys + (logical - e.logical) as u64, e.unwritten))
}

/// Maps a hole at `logical` to `phys`.
pub(crate) fn insert(list: &mut Vec<Extent>, logical: u32, phys: u64) {
    let i = list.partition_point(|e| e.logical <= logical);
    if let Some(prev) = i.checked_sub(1).map(|p| &mut list[p])
        && !prev.unwritten
        && prev.end() == logical as u64
        && prev.phys + prev.len as u64 == phys
        && prev.len < MAX_INIT_LEN
    {
        prev.len += 1;
        return;
    }
    let e = Extent {
        logical,
        len: 1,
        phys,
        unwritten: false,
    };
    list.insert(i, e);
}

/// Marks the unwritten block at `logical` as holding data.
pub(crate) fn mark_written(list: &mut Vec<Extent>, logical: u32) {
    let Some(i) = list
        .partition_point(|e| e.logical <= logical)
        .checked_sub(1)
    else {
        return;
    };
    let e = list[i];
    if !e.unwritten || logical >= e.logical + e.len {
        return;
    }
    let skip = logical - e.logical;
    let mut parts = Vec::new();
    if skip > 0 {
        parts.push(Extent { len: skip, ..e });
    }
    parts.push(Extent {
        logical,
        len: 1,
        phys: e.phys + skip as u64,
        unwritten: false,
    });
    if skip + 1 < e.len {
        parts.push(Extent {
            logical: logical + 1,
            len: e.len - skip - 1,
            phys: e.phys + skip as u64 + 1,
            unwritten: true,
        });
    }
    list.splice(i..=i, parts);
}

/// Drops every block from `keep` on; returns the freed physical ranges.
pub(crate) fn truncate(list: &mut Vec<Extent>, keep: u64) -> Vec<(u64, u64)> {
    let mut freed = Vec::new();
    list.retain_mut(|e| {
        if e.end() <= keep {
            return true;
        }
        let left = keep.saturating_sub(e.logical as u64) as u32;
        freed.push((e.phys + left as u64, (e.len - left) as u64));
        e.len = left;
        left > 0
    });
    freed
}

/// Merges neighbours that are contiguous on disk.
pub(crate) fn normalize(list: &mut Vec<Extent>) {
    let mut out: Vec<Extent> = Vec::with_capacity(list.len());
    for e in list.drain(..) {
        if let Some(p) = out.last_mut()
            && p.unwritten == e.unwritten
            && p.end() == e.logical as u64
            && p.phys + p.len as u64 == e.phys
        {
            let take = (p.max_len() - p.len).min(e.len);
            p.len += take;
            if take < e.len {
                out.push(Extent {
                    logical: e.logical + take,
                    len: e.len - take,
                    phys: e.phys + take as u64,
                    unwritten: e.unwritten,
                });
            }
            continue;
        }
        out.push(e);
    }
    *list = out;
}

/// How many entries fit in a node block, leaving room for the checksum tail.
pub(crate) fn node_capacity(block_size: usize) -> usize {
    (block_size - ENTRY) / ENTRY
}

pub(crate) fn tail_offset(capacity: usize) -> usize {
    ENTRY * (capacity + 1)
}

pub(crate) fn write_leaf(node: &mut [u8], max: usize, extents: &[Extent]) {
    write_header(node, max, extents.len(), 0);
    for (i, e) in extents.iter().enumerate() {
        e.encode(&mut node[(i + 1) * ENTRY..(i + 2) * ENTRY]);
    }
}

/// Writes an index node: `(first logical block, child)` per entry.
pub(crate) fn write_index(node: &mut [u8], max: usize, depth: u16, entries: &[(u32, u64)]) {
    write_header(node, max, entries.len(), depth);
    for (i, &(logical, child)) in entries.iter().enumerate() {
        let e = &mut node[(i + 1) * ENTRY..(i + 2) * ENTRY];
        put_u32(e, 0, logical);
        put_u32(e, 4, child as u32);
        put_u16(e, 8, (child >> 32) as u16);
        put_u16(e, 10, 0);
    }
}

fn write_header(node: &mut [u8], max: usize, count: usize, depth: u16) {
    node[..ENTRY * (max + 1)].fill(0);
    put_u16(node, 0, MAGIC);
    put_u16(node, 2, count as u16);
    put_u16(node, 4, max as u16);
    put_u16(node, 6, depth);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(logical: u32, len: u32, phys: u64, unwritten: bool) -> Extent {
        Extent {
            logical,
            len,
            phys,
            unwritten,
        }
    }

    #[test]
    fn insert_merges_contiguous_blocks() {
        let mut list = Vec::new();
        insert(&mut list, 0, 100);
        insert(&mut list, 1, 101);
        insert(&mut list, 5, 200);
        insert(&mut list, 2, 150);
        assert_eq!(
            list,
            [
                ext(0, 2, 100, false),
                ext(2, 1, 150, false),
                ext(5, 1, 200, false)
            ]
        );
        assert_eq!(find(&list, 1), Some((101, false)));
        assert_eq!(find(&list, 3), None);
    }

    #[test]
    fn mark_written_splits_and_normalize_merges() {
        let mut list = Vec::from([ext(0, 10, 50, true)]);
        mark_written(&mut list, 4);
        assert_eq!(
            list,
            [
                ext(0, 4, 50, true),
                ext(4, 1, 54, false),
                ext(5, 5, 55, true)
            ]
        );
        mark_written(&mut list, 5);
        normalize(&mut list);
        assert_eq!(
            list,
            [
                ext(0, 4, 50, true),
                ext(4, 2, 54, false),
                ext(6, 4, 56, true)
            ]
        );
    }

    #[test]
    fn truncate_frees_tail() {
        let mut list = Vec::from([ext(0, 4, 10, false), ext(8, 4, 30, false)]);
        assert_eq!(truncate(&mut list, 2), [(12, 2), (30, 4)]);
        assert_eq!(list, [ext(0, 2, 10, false)]);
    }

    #[test]
    fn leaf_round_trip() {
        let mut root = [0u8; 60];
        let list = [ext(0, 3, 7, false), ext(9, 2, 1 << 33, true)];
        write_leaf(&mut root, ROOT_ENTRIES, &list);
        let (got, nodes) = collect(&root, 1024, |_, _| unreachable!()).unwrap();
        assert_eq!(got, list);
        assert!(nodes.is_empty());
        let run = lookup(&root, 1024, 1, |_, _| unreachable!()).unwrap();
        assert_eq!(
            run,
            Run {
                phys: Some(8),
                len: 2
            }
        );
        let hole = lookup(&root, 1024, 4, |_, _| unreachable!()).unwrap();
        assert_eq!(hole, Run { phys: None, len: 5 });
    }
}
