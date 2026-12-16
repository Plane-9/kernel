use alloc::vec::Vec;

use crate::{
    Ext4Error, Result,
    bytes::{u16_at, u32_at},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub inode: u32,
    pub name: Vec<u8>, // ext4 names are bytes, not necessarily UTF-8
}

pub(crate) fn parse_block(block: &[u8], out: &mut Vec<DirEntry>) -> Result<()> {
    let mut off = 0;
    while off < block.len() {
        let rest = &block[off..];
        if rest.len() < 8 {
            return Err(Ext4Error::Corrupt("short directory entry"));
        }
        let inode = u32_at(rest, 0);
        let mut rec_len = u16_at(rest, 4) as usize;
        // 65536 doesn't fit in a u16.
        if block.len() == 65536 && (rec_len == 0 || rec_len == 65535) {
            rec_len = 65536;
        }
        let name_len = rest[6] as usize;
        if rec_len < 8 || rec_len % 4 != 0 || rec_len > rest.len() {
            return Err(Ext4Error::Corrupt("bad directory record length"));
        }
        // Inode 0 marks unused space, including checksum tails.
        if inode != 0 {
            if 8 + name_len > rec_len {
                return Err(Ext4Error::Corrupt("directory name too long"));
            }
            out.push(DirEntry { inode, name: rest[8..8 + name_len].to_vec() });
        }
        off += rec_len;
    }
    Ok(())
}