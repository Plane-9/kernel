use alloc::vec::Vec;

use crate::{
    bytes::{put_u16, put_u32, u16_at, u32_at},
    csum::crc32c,
    error::{Ext4Error, Result},
};

pub(crate) const TAIL: usize = 12;
const TAIL_TYPE: u8 = 0xDE;

pub(crate) const FT_REG: u8 = 1;
pub(crate) const FT_DIR: u8 = 2;
pub(crate) const FT_SYMLINK: u8 = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub inode: u32,
    pub name: Vec<u8>, // ext4 names are bytes, not necessarily UTF-8
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Record {
    pub off: usize,
    pub inode: u32,
    pub rec_len: usize,
    pub name_len: usize,
}

impl Record {
    pub fn name<'a>(&self, block: &'a [u8]) -> &'a [u8] {
        &block[self.off + 8..self.off + 8 + self.name_len]
    }
}

/// Bytes an entry with a name of `len` bytes takes.
pub(crate) fn needed(len: usize) -> usize {
    (8 + len + 3) & !3
}

fn put_rec_len(block: &mut [u8], off: usize, len: usize) {
    put_u16(
        block,
        off + 4,
        if len >= 65536 { 0xFFFF } else { len as u16 },
    );
}

/// Every record of a block, unused ones included.
pub(crate) fn records(block: &[u8]) -> Result<Vec<Record>> {
    let mut out = Vec::new();
    let mut off = 0;
    while off < block.len() {
        let rest = &block[off..];
        if rest.len() < 8 {
            return Err(Ext4Error::Corrupt("short directory entry"));
        }
        let inode = u32_at(rest, 0);
        let mut rec_len = u16_at(rest, 4) as usize;
        if block.len() == 65536 && (rec_len == 0 || rec_len == 65535) {
            rec_len = 65536;
        }
        let name_len = rest[6] as usize;
        if rec_len < 8 || rec_len % 4 != 0 || rec_len > rest.len() {
            return Err(Ext4Error::Corrupt("bad directory record length"));
        }
        if inode != 0 && 8 + name_len > rec_len {
            return Err(Ext4Error::Corrupt("directory name too long"));
        }
        out.push(Record {
            off,
            inode,
            rec_len,
            name_len,
        });
        off += rec_len;
    }
    Ok(out)
}

pub(crate) fn parse_block(block: &[u8], out: &mut Vec<DirEntry>) -> Result<()> {
    for r in records(block)?.into_iter().filter(|r| r.inode != 0) {
        out.push(DirEntry {
            inode: r.inode,
            name: r.name(block).to_vec(),
        });
    }
    Ok(())
}

pub(crate) fn find(block: &[u8], name: &[u8]) -> Result<Option<Record>> {
    Ok(records(block)?
        .into_iter()
        .find(|r| r.inode != 0 && r.name(block) == name))
}

fn write_entry(block: &mut [u8], off: usize, rec_len: usize, ino: u32, name: &[u8], ftype: u8) {
    put_u32(block, off, ino);
    put_rec_len(block, off, rec_len);
    block[off + 6] = name.len() as u8;
    block[off + 7] = ftype;
    block[off + 8..off + 8 + name.len()].copy_from_slice(name);
}

/// Puts an entry in the free space of a block; `false` if it doesn't fit.
pub(crate) fn insert(
    block: &mut [u8],
    usable: usize,
    ino: u32,
    name: &[u8],
    ftype: u8,
) -> Result<bool> {
    let need = needed(name.len());
    for r in records(block)?.into_iter().filter(|r| r.off < usable) {
        if r.inode == 0 && r.rec_len >= need {
            write_entry(block, r.off, r.rec_len, ino, name, ftype);
            return Ok(true);
        }
        let used = needed(r.name_len);
        if r.inode != 0 && r.rec_len >= used + need {
            put_rec_len(block, r.off, used);
            write_entry(block, r.off + used, r.rec_len - used, ino, name, ftype);
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes the entry named `name`, giving its space to the previous one.
pub(crate) fn remove(block: &mut [u8], name: &[u8]) -> Result<Option<u32>> {
    let records = records(block)?;
    let Some(i) = records
        .iter()
        .position(|r| r.inode != 0 && r.name(block) == name)
    else {
        return Ok(None);
    };
    let r = records[i];
    match i.checked_sub(1).map(|p| records[p]) {
        Some(prev) => put_rec_len(block, prev.off, prev.rec_len + r.rec_len),
        None => put_u32(block, r.off, 0),
    }
    Ok(Some(r.inode))
}

/// An empty block: one unused record over all of it, and the checksum tail.
pub(crate) fn init_block(block: &mut [u8], csum: bool) {
    block.fill(0);
    let usable = block.len() - if csum { TAIL } else { 0 };
    put_rec_len(block, 0, usable);
    if csum {
        set_tail(block);
    }
}

pub(crate) fn has_tail(block: &[u8]) -> bool {
    let t = block.len() - TAIL;
    u32_at(block, t) == 0
        && u16_at(block, t + 4) == TAIL as u16
        && block[t + 6] == 0
        && block[t + 7] == TAIL_TYPE
}

pub(crate) fn set_tail(block: &mut [u8]) {
    let t = block.len() - TAIL;
    block[t..].fill(0);
    put_rec_len(block, t, TAIL);
    block[t + 7] = TAIL_TYPE;
}

/// Makes room for the checksum tail in a block that lacks one.
pub(crate) fn ensure_tail(block: &mut [u8]) -> Result<()> {
    if has_tail(block) {
        return Ok(());
    }
    let last = *records(block)?
        .last()
        .ok_or(Ext4Error::Corrupt("empty directory block"))?;
    let used = if last.inode == 0 {
        8
    } else {
        needed(last.name_len)
    };
    if last.rec_len < used + TAIL {
        return Err(Ext4Error::Unsupported(
            "directory block without room for a checksum",
        ));
    }
    put_rec_len(block, last.off, last.rec_len - TAIL);
    set_tail(block);
    Ok(())
}

pub(crate) fn seal(block: &mut [u8], inode_seed: u32) {
    let t = block.len() - TAIL;
    let c = crc32c(inode_seed, &block[..t]);
    put_u32(block, block.len() - 4, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_find_remove() {
        let mut block = alloc::vec![0u8; 1024];
        init_block(&mut block, true);
        let usable = 1024 - TAIL;
        assert!(insert(&mut block, usable, 2, b".", FT_DIR).unwrap());
        assert!(insert(&mut block, usable, 2, b"..", FT_DIR).unwrap());
        assert!(insert(&mut block, usable, 12, b"a", FT_REG).unwrap());
        assert!(insert(&mut block, usable, 13, b"bb", FT_REG).unwrap());
        assert!(has_tail(&block));
        assert_eq!(find(&block, b"bb").unwrap().unwrap().inode, 13);

        assert_eq!(remove(&mut block, b"a").unwrap(), Some(12));
        assert!(find(&block, b"a").unwrap().is_none());
        assert_eq!(find(&block, b"bb").unwrap().unwrap().inode, 13);

        let mut names = Vec::new();
        parse_block(&block, &mut names).unwrap();
        let names: Vec<_> = names.into_iter().map(|e| e.name).collect();
        assert_eq!(names, [b".".to_vec(), b"..".to_vec(), b"bb".to_vec()]);
    }

    #[test]
    fn full_block_rejects_insert() {
        let mut block = alloc::vec![0u8; 1024];
        init_block(&mut block, false);
        let name = [b'x'; 250];
        let mut n = 0;
        while insert(&mut block, 1024, 20 + n, &name[..200 + n as usize], FT_REG).unwrap() {
            n += 1;
        }
        assert_eq!(n, 4);
        assert_eq!(
            records(&block)
                .unwrap()
                .iter()
                .map(|r| r.rec_len)
                .sum::<usize>(),
            1024
        );
    }
}
