use alloc::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    vec,
    vec::Vec,
};

use block::BlockDevice;
use spin::{Mutex, RwLock};

use crate::{
    bytes::{put_u32, read_bytes, u32_at, write_bytes},
    dir::{self, DirEntry},
    error::{Ext4Error, Result},
    extent::{self, Extent, Run},
    features::INCOMPAT_EXTENTS,
    group::{self, GroupLoc},
    inode::{FileKind, Inode, ROOT_INODE},
    journal::{self, Journal, State},
    superblock::{
        self, SB_FREE_BLOCKS, SB_FREE_BLOCKS_HI, SB_FREE_INODES, SB_INCOMPAT, SB_LAST_ORPHAN,
        SB_WTIME, SUPERBLOCK_OFFSET, SUPERBLOCK_SIZE, Superblock,
    },
    transaction::Transaction,
};

const MAX_IO: u64 = 64 * 1024;
const MAX_DIR_SIZE: u64 = 1 << 30;
const MAX_SYMLINKS: u32 = 40;
pub(crate) const MAX_SYMLINK_LEN: usize = 4095;

pub struct Ext4 {
    dev: Arc<dyn BlockDevice>,
    pub(crate) sb: Superblock,
    pub(crate) groups: Vec<GroupLoc>,
    pub(crate) lock: RwLock<()>,
    journal: Option<Mutex<Journal>>,
    writable: bool,
    /// How many open files use each inode.
    pub(crate) open: Mutex<BTreeMap<u32, usize>>,
    /// Inodes without links that are kept because they are open, as listed on disk.
    pub(crate) orphans: Mutex<Vec<u32>>,
    clock: fn() -> u64,
}

/// The extents of a file being changed, and the blocks of its tree.
pub(crate) struct Mapping {
    pub extents: Vec<Extent>,
    pub nodes: Vec<u64>,
    pub dirty: bool,
}

fn components(path: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    path.split(|&b| b == b'/').filter(|c| !c.is_empty())
}

impl Ext4 {
    pub fn probe(dev: &dyn BlockDevice) -> bool {
        let mut raw = vec![0u8; SUPERBLOCK_SIZE];
        read_bytes(dev, SUPERBLOCK_OFFSET, &mut raw).is_ok() && Superblock::parse(&raw).is_ok()
    }

    /// Mounts the filesystem on `dev`; `clock` gives the time, in Unix seconds.
    pub fn mount(dev: Arc<dyn BlockDevice>, clock: fn() -> u64) -> Result<Self> {
        let sector = dev.block_size();
        let mut raw = vec![0u8; SUPERBLOCK_SIZE];
        read_bytes(&*dev, SUPERBLOCK_OFFSET, &mut raw)?;
        let sb = Superblock::parse(&raw)?;
        let raw_superblock = raw;

        let bs = sb.block_size as usize;
        if sector == 0 || !bs.is_multiple_of(sector) {
            return Err(Ext4Error::Unsupported("device sector larger than a block"));
        }
        if dev.block_count().saturating_mul(sector as u64) < sb.blocks_count * bs as u64 {
            return Err(Ext4Error::Corrupt("device smaller than the filesystem"));
        }

        let gdt = (sb.first_data_block as u64 + 1) * bs as u64;
        let mut raw = vec![0u8; sb.group_count() as usize * sb.desc_size as usize];
        read_bytes(&*dev, gdt, &mut raw)?;
        let groups = raw
            .chunks(sb.desc_size as usize)
            .map(|d| GroupLoc::parse(d, &sb))
            .collect::<Result<Vec<_>>>()?;

        let mut fs = Self {
            writable: !dev.read_only() && sb.writable() && sb.incompat & INCOMPAT_EXTENTS != 0,
            dev,
            sb,
            groups,
            lock: RwLock::new(()),
            journal: None,
            open: Mutex::new(BTreeMap::new()),
            orphans: Mutex::new(Vec::new()),
            clock,
        };

        if fs.sb.has_journal() {
            match fs.load_journal()? {
                Some((journal, State::Clean)) => fs.journal = Some(Mutex::new(journal)),
                _ => fs.writable = false,
            }
        } else if fs.sb.needs_recovery() {
            fs.writable = false;
        }
        if fs.writable {
            let last = u32_at(&raw_superblock, SB_LAST_ORPHAN);
            fs.load_orphans(last)?;
            fs.release_orphans()?;
        }
        Ok(fs)
    }

    fn load_journal(&self) -> Result<Option<(Journal, State)>> {
        if self.sb.journal_inum == 0 {
            return Ok(None); // external journal
        }
        let inode = self.inode(self.sb.journal_inum)?;
        if !inode.uses_extents() {
            return Ok(None);
        }
        let bs = self.sb.block_size as u64;
        let (extents, _) =
            extent::collect(inode.block(), bs as usize, |b, out| self.read_block(b, out))?;
        let len = inode.size() / bs;
        let mut map = vec![0u64; len as usize];
        for e in extents.iter().filter(|e| !e.unwritten) {
            for i in 0..e.len as u64 {
                if let Some(slot) = map.get_mut(e.logical as usize + i as usize) {
                    *slot = e.phys + i;
                }
            }
        }
        if map.contains(&0) {
            return Err(Ext4Error::Corrupt("journal has holes"));
        }
        Journal::load(bs as usize, map, |b, out| self.read_block(b, out))
    }

    pub fn superblock(&self) -> &Superblock {
        &self.sb
    }

    /// Whether writes are possible: the device, features and journal all allow them.
    pub fn is_writable(&self) -> bool {
        self.writable
    }

    pub(crate) fn now(&self) -> u64 {
        (self.clock)()
    }

    fn block_offset(&self, block: u64, skip: u64, len: usize) -> Result<u64> {
        let bs = self.sb.block_size as u64;
        if block < self.sb.first_data_block as u64
            || block >= self.sb.blocks_count
            || skip + len as u64 > bs.max((self.sb.blocks_count - block) * bs)
        {
            return Err(Ext4Error::Corrupt("block beyond filesystem"));
        }
        Ok(block * bs + skip)
    }

    pub(crate) fn read_block(&self, block: u64, out: &mut [u8]) -> Result<()> {
        let off = self.block_offset(block, 0, out.len())?;
        read_bytes(&*self.dev, off, out)
    }

    pub(crate) fn read_in_block(&self, block: u64, skip: u64, out: &mut [u8]) -> Result<()> {
        let off = self.block_offset(block, skip, out.len())?;
        read_bytes(&*self.dev, off, out)
    }

    /// Writes file data straight to disk; only metadata goes through the journal.
    pub(crate) fn write_data(&self, block: u64, skip: u64, data: &[u8]) -> Result<()> {
        let off = self.block_offset(block, skip, data.len())?;
        write_bytes(&*self.dev, off, data)
    }

    fn inode_pos(&self, ino: u32) -> Result<(u64, usize)> {
        if ino == 0 || ino > self.sb.inodes_count {
            return Err(Ext4Error::Corrupt("inode number out of range"));
        }
        let idx = ino - 1;
        let loc = self.groups[(idx / self.sb.inodes_per_group) as usize];
        let bs = self.sb.block_size as u64;
        let byte = (idx % self.sb.inodes_per_group) as u64 * self.sb.inode_size as u64;
        Ok((loc.inode_table + byte / bs, (byte % bs) as usize))
    }

    pub(crate) fn inode(&self, ino: u32) -> Result<Inode> {
        let (block, off) = self.inode_pos(ino)?;
        let mut raw = vec![0u8; self.sb.inode_size as usize];
        self.read_in_block(block, off as u64, &mut raw)?;
        Inode::parse(ino, raw)
    }

    pub fn read_inode(&self, ino: u32) -> Result<Inode> {
        let _guard = self.lock.read();
        self.inode(ino)
    }

    /// Maps a logical block of a file to its run on disk.
    pub(crate) fn map_block(
        &self,
        inode: &Inode,
        logical: u64,
        mut read: impl FnMut(u64, &mut [u8]) -> Result<()>,
    ) -> Result<Run> {
        if inode.is_inline() {
            return Err(Ext4Error::Unsupported("inline data"));
        }
        let bs = self.sb.block_size as usize;
        if inode.uses_extents() {
            return extent::lookup(inode.block(), bs, logical, read);
        }

        // Indirect block map: 12 direct pointers, then one, two and three levels deep.
        let per = (bs / 4) as u64;
        let hole = Run { phys: None, len: 1 };
        if logical < 12 {
            let p = u32_at(inode.block(), logical as usize * 4) as u64;
            return Ok(if p == 0 {
                hole
            } else {
                Run {
                    phys: Some(p),
                    len: 1,
                }
            });
        }
        let mut rest = logical - 12;
        let mut span = per;
        let mut level = 1;
        while rest >= span {
            rest -= span;
            span *= per;
            level += 1;
            if level > 3 {
                return Err(Ext4Error::Corrupt("logical block out of range"));
            }
        }
        let mut ptr = u32_at(inode.block(), (11 + level) * 4) as u64;
        let mut buf = vec![0u8; bs];
        for _ in 0..level {
            if ptr == 0 {
                return Ok(hole);
            }
            span /= per;
            read(ptr, &mut buf)?;
            ptr = u32_at(&buf, (rest / span) as usize * 4) as u64;
            rest %= span;
        }
        Ok(if ptr == 0 {
            hole
        } else {
            Run {
                phys: Some(ptr),
                len: 1,
            }
        })
    }

    /// Reads file data; returns the number of bytes read.
    pub fn read_at(&self, inode: &Inode, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let _guard = self.lock.read();
        self.read_data(inode, offset, buf)
    }

    fn read_data(&self, inode: &Inode, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let size = inode.size();
        if offset >= size {
            return Ok(0);
        }
        let bs = self.sb.block_size as u64;
        let total = (size - offset).min(buf.len() as u64) as usize;
        let mut done = 0;

        while done < total {
            let pos = offset + done as u64;
            let run = self.map_block(inode, pos / bs, |b, out| self.read_block(b, out))?;
            let skip = pos % bs;
            let n = (run.len * bs - skip).min((total - done) as u64).min(MAX_IO) as usize;
            if n == 0 {
                return Err(Ext4Error::Corrupt("empty extent run"));
            }
            let out = &mut buf[done..done + n];
            match run.phys {
                Some(block) => self.read_in_block(block, skip, out)?,
                None => out.fill(0),
            }
            done += n;
        }
        Ok(done)
    }

    pub fn read_dir(&self, inode: &Inode) -> Result<Vec<DirEntry>> {
        let _guard = self.lock.read();
        let mut entries = Vec::new();
        self.scan_dir(inode, |block| {
            dir::parse_block(block, &mut entries).map(|_| false)
        })?;
        Ok(entries)
    }

    /// Finds `name` in a directory.
    pub fn lookup(&self, inode: &Inode, name: &[u8]) -> Result<Option<u32>> {
        let _guard = self.lock.read();
        self.find_entry(inode, name)
    }

    fn find_entry(&self, inode: &Inode, name: &[u8]) -> Result<Option<u32>> {
        let mut found = None;
        self.scan_dir(inode, |block| {
            found = dir::find(block, name)?.map(|r| r.inode);
            Ok(found.is_some())
        })?;
        Ok(found)
    }

    /// Calls `f` on each block of a directory until it returns true.
    fn scan_dir(&self, inode: &Inode, mut f: impl FnMut(&[u8]) -> Result<bool>) -> Result<()> {
        if inode.kind() != FileKind::Directory {
            return Err(Ext4Error::NotADirectory);
        }
        let bs = self.sb.block_size as u64;
        if inode.size() > MAX_DIR_SIZE || !inode.size().is_multiple_of(bs) {
            return Err(Ext4Error::Corrupt("bad directory size"));
        }
        let mut block = vec![0u8; bs as usize];
        for lblk in 0..inode.size() / bs {
            match self
                .map_block(inode, lblk, |b, out| self.read_block(b, out))?
                .phys
            {
                Some(p) => self.read_block(p, &mut block)?,
                None => continue,
            }
            if f(&block)? {
                break;
            }
        }
        Ok(())
    }

    pub fn read_link(&self, inode: &Inode) -> Result<Vec<u8>> {
        let _guard = self.lock.read();
        self.link_target(inode)
    }

    fn link_target(&self, inode: &Inode) -> Result<Vec<u8>> {
        let len = inode.size() as usize;
        if inode.kind() != FileKind::Symlink || len == 0 || len > MAX_SYMLINK_LEN {
            return Err(Ext4Error::Corrupt("bad symlink"));
        }
        if inode.is_fast_symlink(self.sb.block_size, self.sb.huge_file()) {
            return inode
                .block()
                .get(..len)
                .map(<[u8]>::to_vec)
                .ok_or(Ext4Error::Corrupt("bad fast symlink"));
        }
        let mut target = vec![0u8; len];
        if self.read_data(inode, 0, &mut target)? != len {
            return Err(Ext4Error::Corrupt("short symlink read"));
        }
        Ok(target)
    }

    /// Resolves a path from the root of this filesystem, following symlinks.
    pub fn resolve(&self, path: &[u8]) -> Result<Inode> {
        let _guard = self.lock.read();
        let mut pending: VecDeque<Vec<u8>> = components(path).map(Vec::from).collect();
        let mut inode = self.inode(ROOT_INODE)?;
        let mut links = 0;

        while let Some(name) = pending.pop_front() {
            let child = self.find_entry(&inode, &name)?.ok_or(Ext4Error::NotFound)?;
            let child = self.inode(child)?;

            if child.kind() == FileKind::Symlink {
                links += 1;
                if links > MAX_SYMLINKS {
                    return Err(Ext4Error::TooManySymlinks);
                }
                let target = self.link_target(&child)?;
                if target.starts_with(b"/") {
                    inode = self.inode(ROOT_INODE)?;
                }
                for part in components(&target).rev() {
                    pending.push_front(part.to_vec());
                }
                continue;
            }
            inode = child;
        }
        Ok(inode)
    }

    /// Runs `f` as one transaction: all of its changes reach the disk, or none.
    pub(crate) fn update<T>(&self, f: impl FnOnce(&mut Transaction) -> Result<T>) -> Result<T> {
        if !self.writable {
            return Err(Ext4Error::ReadOnly);
        }
        let _guard = self.lock.write();
        if let Some(journal) = &self.journal {
            let mut journal = journal.lock();
            if !journal.started {
                self.set_recover(true)?;
                journal.start(&*self.dev)?;
            }
        }
        let mut tx = Transaction::default();
        let out = f(&mut tx)?;
        let orphan = tx.orphan;
        self.commit(tx)?;
        if let Some(ino) = orphan {
            self.orphans.lock().insert(0, ino);
        }
        Ok(out)
    }

    /// Flags the journal as in use, so other drivers replay it after a crash.
    fn set_recover(&self, on: bool) -> Result<()> {
        let mut raw = vec![0u8; SUPERBLOCK_SIZE];
        read_bytes(&*self.dev, SUPERBLOCK_OFFSET, &mut raw)?;
        let flags = u32_at(&raw, SB_INCOMPAT);
        let recover = crate::features::INCOMPAT_RECOVER;
        put_u32(
            &mut raw,
            SB_INCOMPAT,
            if on {
                flags | recover
            } else {
                flags & !recover
            },
        );
        superblock::seal(&mut raw);
        write_bytes(&*self.dev, SUPERBLOCK_OFFSET, &raw)
    }

    fn commit(&self, mut tx: Transaction) -> Result<()> {
        let bs = self.sb.block_size as usize;
        let ds = self.sb.desc_size as usize;
        for g in core::mem::take(&mut tx.groups) {
            let loc = self.groups[g as usize];
            let mut bb = vec![0u8; bs];
            let mut ib = vec![0u8; bs];
            tx.read(self, loc.block_bitmap, &mut bb)?;
            tx.read(self, loc.inode_bitmap, &mut ib)?;
            let (block, off) = self.desc_pos(g);
            let d = &mut tx.block_mut(self, block)?[off..off + ds];
            group::seal(&self.sb, g as u32, d, &bb, &ib);
        }

        if tx.free_blocks != 0 || tx.free_inodes != 0 {
            let start = SUPERBLOCK_OFFSET as usize % bs;
            let now = self.now();
            let wide = self.sb.wide();
            let (free_blocks, free_inodes) = (tx.free_blocks, tx.free_inodes);
            let block = tx.block_mut(self, SUPERBLOCK_OFFSET / bs as u64)?;
            let raw = &mut block[start..start + SUPERBLOCK_SIZE];
            let hi = if wide {
                (u32_at(raw, SB_FREE_BLOCKS_HI) as u64) << 32
            } else {
                0
            };
            let blocks =
                (u32_at(raw, SB_FREE_BLOCKS) as u64 | hi).saturating_add_signed(free_blocks);
            put_u32(raw, SB_FREE_BLOCKS, blocks as u32);
            if wide {
                put_u32(raw, SB_FREE_BLOCKS_HI, (blocks >> 32) as u32);
            }
            let inodes = (u32_at(raw, SB_FREE_INODES) as i64 + free_inodes).max(0);
            put_u32(raw, SB_FREE_INODES, inodes as u32);
            put_u32(raw, SB_WTIME, now as u32);
            superblock::seal(raw);
        }

        if tx.blocks.is_empty() {
            return Ok(());
        }
        match &self.journal {
            Some(journal) => journal.lock().commit(&*self.dev, &tx.blocks, self.now()),
            None => {
                journal::write_in_place(&*self.dev, bs, &tx.blocks)?;
                Ok(self.dev.flush()?)
            }
        }
    }

    /// Empties the journal and marks the filesystem clean.
    pub fn unmount(&self) -> Result<()> {
        if self.writable {
            self.release_orphans()?;
        }
        let _guard = self.lock.write();
        if let Some(journal) = &self.journal {
            let mut journal = journal.lock();
            if journal.started {
                journal.stop(&*self.dev)?;
                self.set_recover(false)?;
            }
        }
        Ok(self.dev.flush()?)
    }

    pub(crate) fn desc_pos(&self, g: u64) -> (u64, usize) {
        let bs = self.sb.block_size as u64;
        let pos = (self.sb.first_data_block as u64 + 1) * bs + g * self.sb.desc_size as u64;
        (pos / bs, (pos % bs) as usize)
    }

    pub(crate) fn tx_inode(&self, tx: &Transaction, ino: u32) -> Result<Inode> {
        let (block, off) = self.inode_pos(ino)?;
        let mut buf = vec![0u8; self.sb.block_size as usize];
        tx.read(self, block, &mut buf)?;
        Inode::parse(ino, buf[off..off + self.sb.inode_size as usize].to_vec())
    }

    pub(crate) fn put_inode(&self, tx: &mut Transaction, inode: &mut Inode) -> Result<()> {
        inode.seal(self.sb.csum_seed);
        let (block, off) = self.inode_pos(inode.ino)?;
        let len = inode.raw.len();
        tx.block_mut(self, block)?[off..off + len].copy_from_slice(&inode.raw);
        Ok(())
    }

    pub(crate) fn load_map(&self, tx: &Transaction, inode: &Inode) -> Result<Mapping> {
        if !inode.uses_extents() {
            return Err(Ext4Error::Unsupported("file without extents"));
        }
        let (extents, nodes) =
            extent::collect(inode.block(), self.sb.block_size as usize, |b, out| {
                tx.read(self, b, out)
            })?;
        Ok(Mapping {
            extents,
            nodes,
            dirty: false,
        })
    }
}
