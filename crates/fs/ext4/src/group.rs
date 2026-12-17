use crate::{
    bytes::{put_u16, u16_at, u32_at},
    csum::{crc16, crc32c},
    error::{Ext4Error, Result},
    superblock::Superblock,
};

pub(crate) const BG_INODE_UNINIT: u16 = 0x1;
pub(crate) const BG_BLOCK_UNINIT: u16 = 0x2;

pub(crate) const FREE_BLOCKS: (usize, usize) = (0x0C, 0x2C);
pub(crate) const FREE_INODES: (usize, usize) = (0x0E, 0x2E);
pub(crate) const USED_DIRS: (usize, usize) = (0x10, 0x30);
pub(crate) const ITABLE_UNUSED: (usize, usize) = (0x1C, 0x32);
const FLAGS: usize = 0x12;
const BLOCK_BITMAP_CSUM: (usize, usize) = (0x18, 0x38);
const INODE_BITMAP_CSUM: (usize, usize) = (0x1A, 0x3A);
const CHECKSUM: usize = 0x1E;

/// Where a group keeps its metadata; fixed for the life of the filesystem.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GroupLoc {
    pub block_bitmap: u64,
    pub inode_bitmap: u64,
    pub inode_table: u64,
}

impl GroupLoc {
    pub fn parse(raw: &[u8], sb: &Superblock) -> Result<Self> {
        let wide = |lo: usize, hi: usize| {
            u32_at(raw, lo) as u64
                | if raw.len() >= 64 {
                    (u32_at(raw, hi) as u64) << 32
                } else {
                    0
                }
        };
        let loc = Self {
            block_bitmap: wide(0x00, 0x20),
            inode_bitmap: wide(0x04, 0x24),
            inode_table: wide(0x08, 0x28),
        };
        let table = inode_table_blocks(sb);
        let inside =
            |b: u64, len: u64| b >= sb.first_data_block as u64 && b + len <= sb.blocks_count;
        if !inside(loc.block_bitmap, 1)
            || !inside(loc.inode_bitmap, 1)
            || !inside(loc.inode_table, table)
        {
            return Err(Ext4Error::Corrupt("group metadata outside the filesystem"));
        }
        Ok(loc)
    }
}

pub(crate) fn inode_table_blocks(sb: &Superblock) -> u64 {
    (sb.inodes_per_group as u64 * sb.inode_size as u64).div_ceil(sb.block_size as u64)
}

/// A counter split in two 16-bit halves; the high one exists in 64-byte descriptors.
pub(crate) fn get(d: &[u8], (lo, hi): (usize, usize)) -> u32 {
    u16_at(d, lo) as u32
        | if d.len() >= 64 {
            (u16_at(d, hi) as u32) << 16
        } else {
            0
        }
}

pub(crate) fn set(d: &mut [u8], (lo, hi): (usize, usize), v: u32) {
    put_u16(d, lo, v as u16);
    if d.len() >= 64 {
        put_u16(d, hi, (v >> 16) as u16);
    }
}

pub(crate) fn add(d: &mut [u8], field: (usize, usize), delta: i32) -> Result<()> {
    let v = get(d, field)
        .checked_add_signed(delta)
        .ok_or(Ext4Error::Corrupt("group counter out of range"))?;
    set(d, field, v);
    Ok(())
}

pub(crate) fn flags(d: &[u8]) -> u16 {
    u16_at(d, FLAGS)
}

pub(crate) fn clear_flag(d: &mut [u8], flag: u16) {
    put_u16(d, FLAGS, flags(d) & !flag);
}

/// Recomputes the bitmap and descriptor checksums of group `g`.
pub(crate) fn seal(
    sb: &Superblock,
    g: u32,
    d: &mut [u8],
    block_bitmap: &[u8],
    inode_bitmap: &[u8],
) {
    if let Some(seed) = sb.csum_seed {
        let f = flags(d);
        if f & BG_BLOCK_UNINIT == 0 {
            let c = crc32c(seed, &block_bitmap[..sb.blocks_per_group as usize / 8]);
            set(d, BLOCK_BITMAP_CSUM, c);
        }
        if f & BG_INODE_UNINIT == 0 {
            let c = crc32c(seed, &inode_bitmap[..sb.inodes_per_group as usize / 8]);
            set(d, INODE_BITMAP_CSUM, c);
        }
        put_u16(d, CHECKSUM, 0);
        let c = crc32c(crc32c(seed, &g.to_le_bytes()), d);
        put_u16(d, CHECKSUM, c as u16);
    } else if sb.group_csum() {
        let mut c = crc16(!0, &sb.uuid);
        c = crc16(c, &g.to_le_bytes());
        c = crc16(c, &d[..CHECKSUM]);
        if d.len() > CHECKSUM + 2 {
            c = crc16(c, &d[CHECKSUM + 2..]);
        }
        put_u16(d, CHECKSUM, c);
    }
}

/// Builds the block bitmap that a `BLOCK_UNINIT` group implies.
pub(crate) fn init_block_bitmap(sb: &Superblock, groups: &[GroupLoc], g: u64, bitmap: &mut [u8]) {
    bitmap.fill(0);
    let mark = |bitmap: &mut [u8], b: usize| bitmap[b / 8] |= 1 << (b % 8);
    let start = sb.group_first_block(g);
    let len = sb.group_len(g);

    if sb.has_super(g) {
        let meta = 1 + sb.gdt_blocks() + sb.reserved_gdt as u64;
        (0..meta.min(len) as usize).for_each(|b| mark(bitmap, b));
    }
    let table = inode_table_blocks(sb);
    for loc in groups {
        let blocks = [loc.block_bitmap, loc.inode_bitmap]
            .into_iter()
            .chain(loc.inode_table..loc.inode_table + table);
        for b in blocks.filter(|b| (start..start + len).contains(b)) {
            mark(bitmap, (b - start) as usize);
        }
    }
    (len as usize..bitmap.len() * 8).for_each(|b| mark(bitmap, b));
}

pub(crate) fn init_inode_bitmap(sb: &Superblock, bitmap: &mut [u8]) {
    bitmap.fill(0);
    for b in sb.inodes_per_group as usize..bitmap.len() * 8 {
        bitmap[b / 8] |= 1 << (b % 8);
    }
}
