use alloc::vec::Vec;

use crate::{
    bytes::{put_u16, put_u32, u16_at, u32_at},
    csum::crc32c,
    error::{Ext4Error, Result},
};

pub const ROOT_INODE: u32 = 2;

pub const EXTENTS_FL: u32 = 0x8_0000;
pub const INLINE_DATA_FL: u32 = 0x1000_0000;
pub(crate) const INDEX_FL: u32 = 0x1000;
pub(crate) const HUGE_FILE_FL: u32 = 0x4_0000;
pub(crate) const EA_INODE_FL: u32 = 0x20_0000;
/// Immutable and append-only.
pub(crate) const LOCKED_FL: u32 = 0x10 | 0x20;

pub(crate) const S_IFREG: u16 = 0x8000;
pub(crate) const S_IFDIR: u16 = 0x4000;
pub(crate) const S_IFLNK: u16 = 0xA000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Regular,
    Directory,
    Symlink,
    Other,
}

/// An on-disk inode, kept raw so fields the driver doesn't know survive a rewrite.
#[derive(Debug, Clone)]
pub struct Inode {
    pub ino: u32,
    pub(crate) raw: Vec<u8>,
}

impl Inode {
    pub(crate) fn parse(ino: u32, raw: Vec<u8>) -> Result<Self> {
        if raw.len() < 128 {
            return Err(Ext4Error::Corrupt("short inode"));
        }
        if raw.len() > 128 && 128 + u16_at(&raw, 0x80) as usize > raw.len() {
            return Err(Ext4Error::Corrupt("bad inode extra size"));
        }
        Ok(Self { ino, raw })
    }

    fn extra(&self) -> usize {
        if self.raw.len() > 128 {
            u16_at(&self.raw, 0x80) as usize
        } else {
            0
        }
    }

    /// Whether a field of the large inode area, ending at `end`, is present.
    pub(crate) fn fits(&self, end: usize) -> bool {
        end <= 128 + self.extra()
    }

    pub fn mode(&self) -> u16 {
        u16_at(&self.raw, 0x00)
    }

    pub(crate) fn set_mode(&mut self, mode: u16) {
        put_u16(&mut self.raw, 0x00, mode);
    }

    pub fn kind(&self) -> FileKind {
        match self.mode() & 0xF000 {
            S_IFREG => FileKind::Regular,
            S_IFDIR => FileKind::Directory,
            S_IFLNK => FileKind::Symlink,
            _ => FileKind::Other,
        }
    }

    pub fn uid(&self) -> u32 {
        u16_at(&self.raw, 0x02) as u32 | (u16_at(&self.raw, 0x78) as u32) << 16
    }

    pub fn gid(&self) -> u32 {
        u16_at(&self.raw, 0x18) as u32 | (u16_at(&self.raw, 0x7A) as u32) << 16
    }

    pub(crate) fn set_owner(&mut self, uid: u32, gid: u32) {
        put_u16(&mut self.raw, 0x02, uid as u16);
        put_u16(&mut self.raw, 0x78, (uid >> 16) as u16);
        put_u16(&mut self.raw, 0x18, gid as u16);
        put_u16(&mut self.raw, 0x7A, (gid >> 16) as u16);
    }

    pub fn size(&self) -> u64 {
        u32_at(&self.raw, 0x04) as u64 | (u32_at(&self.raw, 0x6C) as u64) << 32
    }

    pub(crate) fn set_size(&mut self, size: u64) {
        put_u32(&mut self.raw, 0x04, size as u32);
        put_u32(&mut self.raw, 0x6C, (size >> 32) as u32);
    }

    pub fn links(&self) -> u16 {
        u16_at(&self.raw, 0x1A)
    }

    pub(crate) fn set_links(&mut self, n: u16) {
        put_u16(&mut self.raw, 0x1A, n);
    }

    pub fn flags(&self) -> u32 {
        u32_at(&self.raw, 0x20)
    }

    pub(crate) fn set_flags(&mut self, flags: u32) {
        put_u32(&mut self.raw, 0x20, flags);
    }

    pub fn mtime(&self) -> u32 {
        u32_at(&self.raw, 0x10)
    }

    pub fn generation(&self) -> u32 {
        u32_at(&self.raw, 0x64)
    }

    pub fn version(&self) -> u64 {
        let hi = if self.fits(0x9C) {
            u32_at(&self.raw, 0x98)
        } else {
            0
        };
        u32_at(&self.raw, 0x24) as u64 | (hi as u64) << 32
    }

    pub(crate) fn bump_version(&mut self) {
        let v = self.version().wrapping_add(1);
        put_u32(&mut self.raw, 0x24, v as u32);
        if self.fits(0x9C) {
            put_u32(&mut self.raw, 0x98, (v >> 32) as u32);
        }
    }

    pub(crate) fn block(&self) -> &[u8] {
        &self.raw[0x28..0x64]
    }

    pub(crate) fn block_mut(&mut self) -> &mut [u8] {
        &mut self.raw[0x28..0x64]
    }

    /// i_blocks, in 512-byte sectors or filesystem blocks for huge files.
    pub(crate) fn sectors(&self, huge_file: bool) -> u64 {
        let hi = if huge_file {
            u16_at(&self.raw, 0x74) as u64
        } else {
            0
        };
        u32_at(&self.raw, 0x1C) as u64 | hi << 32
    }

    pub(crate) fn add_blocks(&mut self, delta: i64, block_size: u32, huge_file: bool) {
        let unit = if self.flags() & HUGE_FILE_FL != 0 {
            1
        } else {
            block_size as i64 / 512
        };
        let n = self.sectors(huge_file).saturating_add_signed(delta * unit);
        put_u32(&mut self.raw, 0x1C, n as u32);
        if huge_file {
            put_u16(&mut self.raw, 0x74, (n >> 32) as u16);
        }
    }

    pub(crate) fn clear_blocks(&mut self) {
        put_u32(&mut self.raw, 0x1C, 0);
        put_u16(&mut self.raw, 0x74, 0);
    }

    pub(crate) fn file_acl(&self) -> u64 {
        u32_at(&self.raw, 0x68) as u64 | (u16_at(&self.raw, 0x76) as u64) << 32
    }

    pub(crate) fn set_file_acl(&mut self, block: u64) {
        put_u32(&mut self.raw, 0x68, block as u32);
        put_u16(&mut self.raw, 0x76, (block >> 32) as u16);
    }

    pub fn uses_extents(&self) -> bool {
        self.flags() & EXTENTS_FL != 0
    }

    pub fn is_inline(&self) -> bool {
        self.flags() & INLINE_DATA_FL != 0
    }

    /// A symlink whose target lives in `i_block`.
    pub(crate) fn is_fast_symlink(&self, block_size: u32, huge_file: bool) -> bool {
        if self.kind() != FileKind::Symlink || self.is_inline() {
            return false;
        }
        if self.flags() & EA_INODE_FL != 0 {
            return self.size() < 60;
        }
        let ea = if self.file_acl() != 0 {
            block_size as u64 / 512
        } else {
            0
        };
        self.sectors(huge_file) == ea
    }

    /// Sets ctime, and mtime too when `modified`.
    pub(crate) fn touch(&mut self, now: u64, modified: bool) {
        self.set_time(0x0C, Some(0x84), now);
        if modified {
            self.set_time(0x10, Some(0x88), now);
        }
        self.bump_version();
    }

    pub(crate) fn set_mtime(&mut self, secs: u64) {
        self.set_time(0x10, Some(0x88), secs);
    }

    pub(crate) fn set_dtime(&mut self, secs: u64) {
        put_u32(&mut self.raw, 0x14, secs as u32);
    }

    /// Returns the next orphan. The list reuses the field of the deletion time.
    pub(crate) fn next_orphan(&self) -> u32 {
        u32_at(&self.raw, 0x14)
    }

    pub(crate) fn set_next_orphan(&mut self, ino: u32) {
        put_u32(&mut self.raw, 0x14, ino);
    }

    /// Stores a time, with the two extra epoch bits when the inode has room for them.
    pub(crate) fn set_time(&mut self, at: usize, extra: Option<usize>, secs: u64) {
        let secs = secs.min((1 << 34) - 1) as i64;
        match extra.filter(|&e| self.fits(e + 4)) {
            Some(e) => {
                let low = secs as i32;
                let epoch = ((secs - low as i64) >> 32) as u32 & 0x3;
                put_u32(&mut self.raw, at, low as u32);
                put_u32(&mut self.raw, e, epoch);
            }
            None => put_u32(&mut self.raw, at, secs.min(i32::MAX as i64) as u32),
        }
    }

    pub(crate) fn csum_seed(&self, fs_seed: u32) -> u32 {
        crc32c(
            crc32c(fs_seed, &self.ino.to_le_bytes()),
            &self.generation().to_le_bytes(),
        )
    }

    pub(crate) fn seal(&mut self, fs_seed: Option<u32>) {
        let Some(seed) = fs_seed else { return };
        let hi = self.fits(0x84);
        put_u16(&mut self.raw, 0x7C, 0);
        if hi {
            put_u16(&mut self.raw, 0x82, 0);
        }
        let c = crc32c(self.csum_seed(seed), &self.raw);
        put_u16(&mut self.raw, 0x7C, c as u16);
        if hi {
            put_u16(&mut self.raw, 0x82, (c >> 16) as u16);
        }
    }
}
