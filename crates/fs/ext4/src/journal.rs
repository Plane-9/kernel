//! A JBD2 journal in ordered mode: every transaction is logged, committed and
//! checkpointed before the next one starts, so the log holds at most one.

use alloc::{collections::BTreeMap, vec, vec::Vec};

use block::BlockDevice;

use crate::{
    bytes::{be32_at, put_be32, put_be64, write_bytes},
    csum::crc32c,
    error::{Ext4Error, Result},
};

const MAGIC: u32 = 0xC03B_3998;
const DESCRIPTOR: u32 = 1;
const COMMIT: u32 = 2;
const SUPERBLOCK_V1: u32 = 3;
const SUPERBLOCK_V2: u32 = 4;
const REVOKE: u32 = 5;

const COMPAT_CHECKSUM: u32 = 0x1;
const INCOMPAT_REVOKE: u32 = 0x1;
const INCOMPAT_64BIT: u32 = 0x2;
const INCOMPAT_CSUM_V2: u32 = 0x8;
const INCOMPAT_CSUM_V3: u32 = 0x10;
const KNOWN_INCOMPAT: u32 = INCOMPAT_REVOKE | INCOMPAT_64BIT | INCOMPAT_CSUM_V2 | INCOMPAT_CSUM_V3;

const FLAG_ESCAPE: u32 = 0x1;
const FLAG_SAME_UUID: u32 = 0x2;
const FLAG_LAST_TAG: u32 = 0x8;

const SB_SEQUENCE: usize = 0x18;
const SB_START: usize = 0x1C;
const SB_CHECKSUM: usize = 0xFC;
const CSUM_CRC32C: u8 = 4;

pub(crate) enum State {
    /// Nothing to replay.
    Clean,
    /// The log holds a transaction that was never checkpointed.
    NeedsRecovery,
}

pub(crate) struct Journal {
    /// Journal block number to filesystem block number.
    map: Vec<u64>,
    sb: Vec<u8>,
    block_size: usize,
    first: u32,
    len: u32,
    sequence: u32,
    wide: bool,
    v3: bool,
    csum_seed: Option<u32>,
    pub started: bool,
}

impl Journal {
    /// Parses the journal superblock; `None` when the journal format can't be written.
    pub fn load(
        block_size: usize,
        map: Vec<u64>,
        read: impl Fn(u64, &mut [u8]) -> Result<()>,
    ) -> Result<Option<(Self, State)>> {
        let first_block = *map.first().ok_or(Ext4Error::Corrupt("empty journal"))?;
        let mut sb = vec![0u8; block_size];
        read(first_block, &mut sb)?;

        let kind = be32_at(&sb, 4);
        if be32_at(&sb, 0) != MAGIC || !matches!(kind, SUPERBLOCK_V1 | SUPERBLOCK_V2) {
            return Err(Ext4Error::Corrupt("bad journal superblock"));
        }
        if be32_at(&sb, 0xC) as usize != block_size {
            return Ok(None);
        }
        let (compat, incompat) = match kind {
            SUPERBLOCK_V2 => (be32_at(&sb, 0x24), be32_at(&sb, 0x28)),
            _ => (0, 0),
        };
        let csum = incompat & (INCOMPAT_CSUM_V2 | INCOMPAT_CSUM_V3) != 0;
        if incompat & !KNOWN_INCOMPAT != 0 || (compat & COMPAT_CHECKSUM != 0 && !csum) {
            return Ok(None);
        }

        let csum_seed = csum.then(|| crc32c(!0, &sb[0x30..0x40]));
        if csum {
            if sb[0x50] != CSUM_CRC32C {
                return Ok(None);
            }
            if superblock_csum(&sb) != be32_at(&sb, SB_CHECKSUM) {
                return Err(Ext4Error::Corrupt("bad journal superblock checksum"));
            }
        }

        let len = be32_at(&sb, 0x10);
        let first = be32_at(&sb, 0x14);
        if len as usize > map.len() || first == 0 || first >= len {
            return Err(Ext4Error::Corrupt("bad journal geometry"));
        }

        let journal = Self {
            map,
            block_size,
            first,
            len,
            sequence: be32_at(&sb, SB_SEQUENCE),
            wide: incompat & INCOMPAT_64BIT != 0,
            v3: incompat & INCOMPAT_CSUM_V3 != 0,
            csum_seed,
            sb,
            started: false,
        };

        let start = be32_at(&journal.sb, SB_START);
        if start >= len {
            return Err(Ext4Error::Corrupt("bad journal start"));
        }
        let state = match start {
            0 => State::Clean,
            _ => journal.scan(start, &read)?,
        };
        Ok(Some((journal, state)))
    }

    /// Replay starts at s_start and expects s_sequence there; it only applies a
    /// transaction whose commit block made it to disk.
    fn scan(&self, start: u32, read: &impl Fn(u64, &mut [u8]) -> Result<()>) -> Result<State> {
        let mut block = vec![0u8; self.block_size];
        let mut pos = start;
        for _ in 0..self.len {
            read(self.map[pos as usize], &mut block)?;
            if be32_at(&block, 0) != MAGIC || be32_at(&block, 8) != self.sequence {
                return Ok(State::Clean);
            }
            let skip = match be32_at(&block, 4) {
                DESCRIPTOR => 1 + self.tag_count(&block),
                REVOKE => 1,
                COMMIT => return Ok(State::NeedsRecovery),
                _ => return Ok(State::Clean),
            };
            pos += skip;
            if pos >= self.len {
                pos = self.first + (pos - self.len);
            }
        }
        Ok(State::Clean)
    }

    fn tag_count(&self, desc: &[u8]) -> u32 {
        let mut off = 12;
        let mut count = 0;
        while off + self.tag_size() <= desc.len() {
            let flags = match self.v3 {
                true => be32_at(desc, off + 4),
                false => u16::from_be_bytes([desc[off + 6], desc[off + 7]]) as u32,
            };
            count += 1;
            off += self.tag_size() + if flags & FLAG_SAME_UUID == 0 { 16 } else { 0 };
            if flags & FLAG_LAST_TAG != 0 {
                break;
            }
        }
        count
    }

    /// Points the log at its first block; replay from there finds nothing until a commit.
    pub fn start(&mut self, dev: &dyn BlockDevice) -> Result<()> {
        put_be32(&mut self.sb, SB_START, self.first);
        put_be32(&mut self.sb, SB_SEQUENCE, self.sequence);
        self.write_superblock(dev)?;
        dev.flush()?;
        self.started = true;
        Ok(())
    }

    /// Marks the log empty.
    pub fn stop(&mut self, dev: &dyn BlockDevice) -> Result<()> {
        put_be32(&mut self.sb, SB_START, 0);
        put_be32(&mut self.sb, SB_SEQUENCE, self.sequence);
        self.write_superblock(dev)?;
        dev.flush()?;
        self.started = false;
        Ok(())
    }

    fn write_superblock(&mut self, dev: &dyn BlockDevice) -> Result<()> {
        if self.csum_seed.is_some() {
            let c = superblock_csum(&self.sb);
            put_be32(&mut self.sb, SB_CHECKSUM, c);
        }
        self.write_log(dev, 0, &self.sb)
    }

    fn tag_size(&self) -> usize {
        match (self.v3, self.wide) {
            (true, _) => 16,
            (false, true) => 12,
            (false, false) => 8,
        }
    }

    /// Writes `blocks` to the log, commits them, then to their place.
    pub fn commit(
        &mut self,
        dev: &dyn BlockDevice,
        blocks: &BTreeMap<u64, Vec<u8>>,
        now: u64,
    ) -> Result<()> {
        let bs = self.block_size;
        let space = bs - 12 - if self.csum_seed.is_some() { 4 } else { 0 };

        let mut log: Vec<Vec<u8>> = Vec::new();
        let mut pending: Vec<(u64, Vec<u8>)> =
            blocks.iter().map(|(&b, d)| (b, d.clone())).collect();
        pending.reverse();
        while !pending.is_empty() {
            let mut desc = vec![0u8; bs];
            self.header(&mut desc, DESCRIPTOR);
            let desc_at = log.len();
            log.push(Vec::new());

            let mut used = 12;
            let mut last_tag = 0;
            while let Some((block, mut data)) = pending.pop() {
                let first = used == 12;
                let need = self.tag_size() + if first { 16 } else { 0 };
                if used + need > space {
                    pending.push((block, data));
                    break;
                }
                let mut flags = if first { 0 } else { FLAG_SAME_UUID };
                if be32_at(&data, 0) == MAGIC {
                    flags |= FLAG_ESCAPE;
                    data[..4].fill(0);
                }
                let tag_csum = self
                    .csum_seed
                    .map(|seed| crc32c(crc32c(seed, &self.sequence.to_be_bytes()), &data));
                self.write_tag(&mut desc[used..], block, flags, tag_csum);
                if first {
                    desc[used + self.tag_size()..used + need].copy_from_slice(&self.sb[0x30..0x40]);
                }
                last_tag = used;
                used += need;
                log.push(data);
            }
            self.set_tag_flag(&mut desc[last_tag..], FLAG_LAST_TAG);
            if let Some(seed) = self.csum_seed {
                let c = crc32c(seed, &desc);
                put_be32(&mut desc, bs - 4, c);
            }
            log[desc_at] = desc;
        }

        if self.first as usize + log.len() + 1 > self.len as usize {
            return Err(Ext4Error::NoSpace);
        }

        for (i, data) in log.iter().enumerate() {
            self.write_log(dev, self.first + i as u32, data)?;
        }
        dev.flush()?;

        let mut commit = vec![0u8; bs];
        self.header(&mut commit, COMMIT);
        put_be64(&mut commit, 0x30, now);
        if let Some(seed) = self.csum_seed {
            let c = crc32c(seed, &commit);
            put_be32(&mut commit, 0x10, c);
        }
        self.write_log(dev, self.first + log.len() as u32, &commit)?;
        dev.flush()?;

        write_in_place(dev, bs, blocks)?;
        dev.flush()?;

        self.sequence = self.sequence.wrapping_add(1);
        put_be32(&mut self.sb, SB_SEQUENCE, self.sequence);
        self.write_superblock(dev)
    }

    fn header(&self, block: &mut [u8], kind: u32) {
        put_be32(block, 0, MAGIC);
        put_be32(block, 4, kind);
        put_be32(block, 8, self.sequence);
    }

    fn write_tag(&self, tag: &mut [u8], block: u64, flags: u32, csum: Option<u32>) {
        put_be32(tag, 0, block as u32);
        if self.v3 {
            put_be32(tag, 4, flags);
            put_be32(tag, 8, (block >> 32) as u32);
            put_be32(tag, 12, csum.unwrap_or(0));
        } else {
            tag[4..6].copy_from_slice(&(csum.unwrap_or(0) as u16).to_be_bytes());
            tag[6..8].copy_from_slice(&(flags as u16).to_be_bytes());
            if self.wide {
                put_be32(tag, 8, (block >> 32) as u32);
            }
        }
    }

    fn set_tag_flag(&self, tag: &mut [u8], flag: u32) {
        if self.v3 {
            let f = be32_at(tag, 4) | flag;
            put_be32(tag, 4, f);
        } else {
            let f = u16::from_be_bytes([tag[6], tag[7]]) | flag as u16;
            tag[6..8].copy_from_slice(&f.to_be_bytes());
        }
    }

    fn write_log(&self, dev: &dyn BlockDevice, at: u32, data: &[u8]) -> Result<()> {
        let block = self.map[at as usize];
        write_bytes(dev, block * self.block_size as u64, data)
    }
}

fn superblock_csum(sb: &[u8]) -> u32 {
    let mut copy = sb[..1024].to_vec();
    copy[SB_CHECKSUM..SB_CHECKSUM + 4].fill(0);
    crc32c(!0, &copy)
}

/// Writes blocks to their place, merging neighbours into one request.
pub(crate) fn write_in_place(
    dev: &dyn BlockDevice,
    block_size: usize,
    blocks: &BTreeMap<u64, Vec<u8>>,
) -> Result<()> {
    let mut run: Option<(u64, Vec<u8>)> = None;
    for (&block, data) in blocks {
        if let Some((start, buf)) = &mut run
            && *start + (buf.len() / block_size) as u64 == block
            && buf.len() < 64 * 1024
        {
            buf.extend_from_slice(data);
            continue;
        }
        if let Some((start, buf)) = run.take() {
            write_bytes(dev, start * block_size as u64, &buf)?;
        }
        run = Some((block, data.clone()));
    }
    if let Some((start, buf)) = run {
        write_bytes(dev, start * block_size as u64, &buf)?;
    }
    Ok(())
}
