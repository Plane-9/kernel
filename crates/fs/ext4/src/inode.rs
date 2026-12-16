use crate::{Ext4Error, Result, bytes::{u16_at, u32_at}};

pub const EXTENTS_FL: u32 = 0x8_0000;
pub const INLINE_DATA_FL: u32 = 0x1000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind { Regular, Directory, Symlink, Other }

#[derive(Debug, Clone)]
pub struct Inode {
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub links: u16,
    pub size: u64,
    pub mtime: u32,
    pub flags: u32,
    pub block: [u8; 60],
}

impl Inode {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() < 128 {
            return Err(Ext4Error::Corrupt("short inode"));
        }
        let mut block = [0u8; 60];
        block.copy_from_slice(&raw[0x28..0x28 + 60]);
        Ok(Self {
            mode: u16_at(raw, 0x00),
            uid: u16_at(raw, 0x02) as u32 | (u16_at(raw, 0x78) as u32) << 16,
            gid: u16_at(raw, 0x18) as u32 | (u16_at(raw, 0x7A) as u32) << 16,
            links: u16_at(raw, 0x1A),
            size: u32_at(raw, 0x04) as u64 | (u32_at(raw, 0x6C) as u64) << 32,
            mtime: u32_at(raw, 0x10),
            flags: u32_at(raw, 0x20),
            block,
        })
    }

    pub fn kind(&self) -> FileKind {
        match self.mode & 0xF000 {
            0x8000 => FileKind::Regular,
            0x4000 => FileKind::Directory,
            0xA000 => FileKind::Symlink,
            _ => FileKind::Other,
        }
    }

    pub fn uses_extents(&self) -> bool { self.flags & EXTENTS_FL != 0 }
    pub fn is_inline(&self) -> bool { self.flags & INLINE_DATA_FL != 0 }
}