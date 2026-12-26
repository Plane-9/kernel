use alloc::{vec, vec::Vec};
use fsp::Owner;

use crate::{
    bytes::{put_u32, u32_at},
    csum::crc32c,
    dir::{self, FT_DIR, FT_REG, FT_SYMLINK},
    error::{Ext4Error, Result},
    extent::{self, MAX_DEPTH, ROOT_ENTRIES},
    fs::{Ext4, MAX_SYMLINK_LEN, Mapping},
    inode::{
        EXTENTS_FL, FileKind, INDEX_FL, Inode, LOCKED_FL, ROOT_INODE, S_IFDIR, S_IFLNK, S_IFREG,
    },
    superblock::{self, SB_LAST_ORPHAN, SUPERBLOCK_OFFSET, SUPERBLOCK_SIZE},
    transaction::Transaction,
};

/// Larger writes are split, so one transaction stays small enough for the journal.
const MAX_WRITE: usize = 1 << 20;
const LINK_MAX: u16 = 65000;
const XATTR_MAGIC: u32 = 0xEA02_0000;

pub enum NewNode<'a> {
    File,
    Directory,
    Symlink(&'a [u8]),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Attr {
    pub perm: Option<u16>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mtime: Option<u64>,
    pub size: Option<u64>,
}

fn check_name(name: &[u8]) -> Result<()> {
    if name.is_empty()
        || name.len() > 255
        || name == b"."
        || name == b".."
        || name.contains(&b'/')
        || name.contains(&0)
    {
        return Err(Ext4Error::InvalidName);
    }
    Ok(())
}

fn file_type(inode: &Inode) -> u8 {
    match inode.kind() {
        FileKind::Regular => FT_REG,
        FileKind::Directory => FT_DIR,
        FileKind::Symlink => FT_SYMLINK,
        FileKind::Other => 0,
    }
}

/// A removed directory takes no new entries, even while it is open.
fn check_dir(inode: &Inode) -> Result<()> {
    if inode.links() == 0 || inode.mode() == 0 {
        return Err(Ext4Error::Stale);
    }
    match inode.kind() {
        FileKind::Directory => Ok(()),
        _ => Err(Ext4Error::NotADirectory),
    }
}

/// Full blocks of new data, merged into one write while they are contiguous.
struct DataRun {
    start: u64,
    data: Vec<u8>,
}

impl DataRun {
    fn push(&mut self, fs: &Ext4, block: u64, data: &[u8]) -> Result<()> {
        let bs = data.len();
        if self.data.is_empty()
            || self.start + (self.data.len() / bs) as u64 != block
            || self.data.len() >= 256 * 1024
        {
            self.flush(fs)?;
            self.start = block;
        }
        self.data.extend_from_slice(data);
        Ok(())
    }

    fn flush(&mut self, fs: &Ext4) -> Result<()> {
        if !self.data.is_empty() {
            fs.write_data(self.start, 0, &self.data)?;
            self.data.clear();
        }
        Ok(())
    }
}

impl Ext4 {
    /// Fails if the inode was removed, unless a file still has it open.
    pub(crate) fn check_live(&self, inode: &Inode) -> Result<()> {
        if inode.mode() == 0 || (inode.links() == 0 && !self.is_open(inode.ino)) {
            return Err(Ext4Error::Stale);
        }
        Ok(())
    }

    fn check_file(&self, inode: &Inode) -> Result<()> {
        self.check_live(inode)?;
        match inode.kind() {
            FileKind::Regular if inode.flags() & LOCKED_FL != 0 => Err(Ext4Error::ReadOnly),
            FileKind::Regular => Ok(()),
            FileKind::Directory => Err(Ext4Error::IsADirectory),
            _ => Err(Ext4Error::NotRegularFile),
        }
    }

    fn is_open(&self, ino: u32) -> bool {
        self.open.lock().contains_key(&ino)
    }

    /// Keeps an inode usable until `close`, even once it has no links.
    pub fn open(&self, ino: u32) -> Result<()> {
        // No removal can happen between the check and the count.
        let _guard = self.lock.read();
        self.check_live(&self.inode(ino)?)?;
        *self.open.lock().entry(ino).or_insert(0) += 1;
        Ok(())
    }

    /// Ends an `open`. The last one frees an inode without links.
    pub fn close(&self, ino: u32) -> Result<()> {
        {
            let mut open = self.open.lock();
            match open.get_mut(&ino) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    return Ok(());
                }
                _ => open.remove(&ino),
            };
        }
        if self.orphans.lock().contains(&ino) {
            self.release_orphan(ino)?;
        }
        Ok(())
    }

    /// Reads the list of orphans that starts at `first`.
    pub(crate) fn load_orphans(&self, first: u32) -> Result<()> {
        let mut orphans = Vec::new();
        let mut next = first;
        while next != 0 {
            if orphans.contains(&next) {
                return Err(Ext4Error::Corrupt("the orphan list has a loop"));
            }
            orphans.push(next);
            next = self.inode(next)?.next_orphan();
        }
        *self.orphans.lock() = orphans;
        Ok(())
    }

    /// Frees every orphan. Those with links were being truncated elsewhere, and are left alone.
    pub(crate) fn release_orphans(&self) -> Result<()> {
        let orphans = self.orphans.lock().clone();
        for ino in orphans {
            if self.read_inode(ino)?.links() == 0 {
                self.release_orphan(ino)?;
            }
        }
        Ok(())
    }

    fn set_first_orphan(&self, tx: &mut Transaction, ino: u32) -> Result<()> {
        let bs = self.bs();
        let start = (SUPERBLOCK_OFFSET % bs) as usize;
        let block = tx.block_mut(self, SUPERBLOCK_OFFSET / bs)?;
        let raw = &mut block[start..start + SUPERBLOCK_SIZE];
        put_u32(raw, SB_LAST_ORPHAN, ino);
        superblock::seal(raw);
        Ok(())
    }

    /// Lists an inode as an orphan, so that it is freed even after a crash.
    /// The caller stores `inode`.
    fn add_orphan(&self, tx: &mut Transaction, inode: &mut Inode) -> Result<()> {
        inode.set_next_orphan(self.orphans.lock().first().copied().unwrap_or(0));
        self.set_first_orphan(tx, inode.ino)?;
        tx.orphan = Some(inode.ino);
        Ok(())
    }

    fn release_orphan(&self, ino: u32) -> Result<()> {
        self.update(|tx| {
            let (previous, next) = {
                let orphans = self.orphans.lock();
                let Some(at) = orphans.iter().position(|&orphan| orphan == ino) else {
                    return Ok(());
                };
                let previous = at.checked_sub(1).map(|before| orphans[before]);
                (previous, orphans.get(at + 1).copied().unwrap_or(0))
            };
            match previous {
                None => self.set_first_orphan(tx, next)?,
                Some(previous) => {
                    let mut previous = self.tx_inode(tx, previous)?;
                    previous.set_next_orphan(next);
                    self.put_inode(tx, &mut previous)?;
                }
            }
            let mut inode = self.tx_inode(tx, ino)?;
            self.release(tx, &mut inode)?;
            self.put_inode(tx, &mut inode)
        })?;
        self.orphans.lock().retain(|&orphan| orphan != ino);
        Ok(())
    }

    fn bs(&self) -> u64 {
        self.sb.block_size as u64
    }

    fn add_blocks(&self, inode: &mut Inode, delta: i64) {
        inode.add_blocks(delta, self.sb.block_size, self.sb.huge_file());
    }

    fn inode_goal(&self, ino: u32) -> u64 {
        self.sb
            .group_first_block(((ino - 1) / self.sb.inodes_per_group) as u64)
    }

    /// Where to put logical block `logical`: right after its neighbour, if any.
    fn goal(&self, inode: &Inode, map: &Mapping, logical: u32) -> u64 {
        let i = map.extents.partition_point(|e| e.logical <= logical);
        match i.checked_sub(1).map(|i| map.extents[i]) {
            Some(e) => e.phys + (logical - e.logical) as u64,
            None => map
                .extents
                .first()
                .map_or(self.inode_goal(inode.ino), |e| e.phys),
        }
    }

    /// Writes a mapping back into the inode, rebuilding its tree from the extent list.
    pub(crate) fn store_map(
        &self,
        tx: &mut Transaction,
        inode: &mut Inode,
        map: &mut Mapping,
    ) -> Result<()> {
        if !map.dirty {
            return Ok(());
        }
        extent::normalize(&mut map.extents);
        let bs = self.sb.block_size as usize;
        let cap = extent::node_capacity(bs);
        let old = map.nodes.len() as i64;
        let mut pool = core::mem::take(&mut map.nodes);
        pool.reverse();
        let goal = map
            .extents
            .first()
            .map_or(self.inode_goal(inode.ino), |e| e.phys);
        let seed = self.sb.csum_seed.map(|s| inode.csum_seed(s));

        let mut take = |tx: &mut Transaction, nodes: &mut Vec<u64>| -> Result<u64> {
            let b = match pool.pop() {
                Some(b) => b,
                None => self.alloc_block(tx, goal)?,
            };
            nodes.push(b);
            Ok(b)
        };
        let seal = |node: &mut [u8]| {
            if let Some(seed) = seed {
                let t = extent::tail_offset(cap);
                let c = crc32c(seed, &node[..t]);
                put_u32(node, t, c);
            }
        };

        let mut nodes = Vec::new();
        if map.extents.len() <= ROOT_ENTRIES {
            extent::write_leaf(inode.block_mut(), ROOT_ENTRIES, &map.extents);
        } else {
            let mut level = Vec::new();
            for chunk in map.extents.chunks(cap) {
                let b = take(tx, &mut nodes)?;
                let node = tx.new_block(self, b);
                extent::write_leaf(node, cap, chunk);
                seal(node);
                level.push((chunk[0].logical, b));
            }
            let mut depth = 1;
            while level.len() > ROOT_ENTRIES {
                if depth >= MAX_DEPTH {
                    return Err(Ext4Error::NoSpace);
                }
                let mut next = Vec::new();
                for chunk in level.chunks(cap) {
                    let b = take(tx, &mut nodes)?;
                    let node = tx.new_block(self, b);
                    extent::write_index(node, cap, depth, chunk);
                    seal(node);
                    next.push((chunk[0].0, b));
                }
                level = next;
                depth += 1;
            }
            extent::write_index(inode.block_mut(), ROOT_ENTRIES, depth, &level);
        }

        for b in pool {
            tx.blocks.remove(&b);
            self.free_blocks(tx, b, 1)?;
        }
        self.add_blocks(inode, nodes.len() as i64 - old);
        map.nodes = nodes;
        map.dirty = false;
        Ok(())
    }

    /// Lets a file without blocks use extents, the only mapping that can grow here.
    fn ensure_extents(&self, inode: &mut Inode) -> Result<()> {
        if inode.uses_extents() {
            return Ok(());
        }
        if inode.is_inline() || inode.sectors(self.sb.huge_file()) != 0 {
            return Err(Ext4Error::Unsupported("file without extents"));
        }
        inode.set_flags(inode.flags() | EXTENTS_FL);
        extent::write_leaf(inode.block_mut(), ROOT_ENTRIES, &[]);
        Ok(())
    }

    /// Zeroes the end of the block holding byte `size`, so growing never exposes old bytes.
    fn zero_tail(&self, map: &Mapping, size: u64) -> Result<()> {
        let bs = self.bs();
        if size.is_multiple_of(bs) {
            return Ok(());
        }
        if let Some((p, false)) = extent::find(&map.extents, (size / bs) as u32) {
            self.write_data(p, size % bs, &vec![0u8; (bs - size % bs) as usize])?;
        }
        Ok(())
    }

    fn write_file(
        &self,
        tx: &mut Transaction,
        inode: &mut Inode,
        offset: u64,
        buf: &[u8],
    ) -> Result<()> {
        let bs = self.bs();
        let end = offset + buf.len() as u64;
        if end.div_ceil(bs) > u32::MAX as u64 {
            return Err(Ext4Error::NoSpace);
        }
        let old = inode.size();
        let mut map = self.load_map(tx, inode)?;
        if offset > old {
            self.zero_tail(&map, old)?;
        }

        let mut run = DataRun {
            start: 0,
            data: Vec::new(),
        };
        let mut block = vec![0u8; bs as usize];
        let mut added = 0;
        let first = (offset / bs) as u32;
        let mut goal = self.goal(inode, &map, first);
        for lblk in first..=((end - 1) / bs) as u32 {
            let lo = offset.max(lblk as u64 * bs);
            let hi = end.min((lblk as u64 + 1) * bs);
            let chunk = &buf[(lo - offset) as usize..(hi - offset) as usize];
            let skip = (lo % bs) as usize;

            let phys = match extent::find(&map.extents, lblk) {
                Some((p, false)) => {
                    run.flush(self)?;
                    self.write_data(p, skip as u64, chunk)?;
                    goal = p + 1;
                    continue;
                }
                Some((p, true)) => {
                    extent::mark_written(&mut map.extents, lblk);
                    p
                }
                None => {
                    let p = self.alloc_block(tx, goal)?;
                    extent::insert(&mut map.extents, lblk, p);
                    added += 1;
                    p
                }
            };
            map.dirty = true;
            block.fill(0);
            block[skip..skip + chunk.len()].copy_from_slice(chunk);
            run.push(self, phys, &block)?;
            goal = phys + 1;
        }
        run.flush(self)?;

        self.add_blocks(inode, added);
        self.store_map(tx, inode, &mut map)?;
        if end > old {
            inode.set_size(end);
        }
        Ok(())
    }

    fn resize(&self, tx: &mut Transaction, inode: &mut Inode, size: u64) -> Result<()> {
        let old = inode.size();
        if size == old {
            return Ok(());
        }
        self.ensure_extents(inode)?;
        let bs = self.bs();
        if size.div_ceil(bs) > u32::MAX as u64 {
            return Err(Ext4Error::NoSpace);
        }
        let mut map = self.load_map(tx, inode)?;
        if size > old {
            self.zero_tail(&map, old)?;
        } else {
            let freed = extent::truncate(&mut map.extents, size.div_ceil(bs));
            let mut count = 0;
            for (start, len) in freed {
                self.free_blocks(tx, start, len)?;
                count += len as i64;
            }
            self.add_blocks(inode, -count);
            map.dirty = count > 0;
            self.zero_tail(&map, size)?;
            self.store_map(tx, inode, &mut map)?;
        }
        inode.set_size(size);
        Ok(())
    }

    /// Writes at `offset`, growing the file as needed. Returns the bytes written,
    /// which may be fewer than `buf` holds.
    pub fn write(&self, ino: u32, offset: u64, buf: &[u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let buf = &buf[..buf.len().min(MAX_WRITE)];
        self.update(|tx| {
            let mut inode = self.tx_inode(tx, ino)?;
            self.check_file(&inode)?;
            self.ensure_extents(&mut inode)?;
            self.write_file(tx, &mut inode, offset, buf)?;
            inode.touch(self.now(), true);
            self.put_inode(tx, &mut inode)?;
            Ok(buf.len())
        })
    }

    pub fn truncate(&self, ino: u32, size: u64) -> Result<()> {
        self.set_attr(
            ino,
            &Attr {
                size: Some(size),
                ..Attr::default()
            },
        )
    }

    pub fn set_attr(&self, ino: u32, attr: &Attr) -> Result<()> {
        self.update(|tx| {
            let mut inode = self.tx_inode(tx, ino)?;
            self.check_live(&inode)?;
            if let Some(size) = attr.size {
                self.check_file(&inode)?;
                self.resize(tx, &mut inode, size)?;
            }
            if let Some(perm) = attr.perm {
                inode.set_mode((inode.mode() & 0xF000) | (perm & 0o7777));
            }
            if attr.uid.is_some() || attr.gid.is_some() {
                let uid = attr.uid.unwrap_or(inode.uid());
                inode.set_owner(uid, attr.gid.unwrap_or(inode.gid()));
            }
            inode.touch(self.now(), attr.size.is_some());
            if let Some(mtime) = attr.mtime {
                inode.set_mtime(mtime);
            }
            self.put_inode(tx, &mut inode)
        })
    }

    fn new_inode(&self, tx: &Transaction, ino: u32, mode: u16) -> Result<Inode> {
        let generation = self.tx_inode(tx, ino)?.generation().wrapping_add(1);
        let mut raw = vec![0u8; self.sb.inode_size as usize];
        if raw.len() > 128 {
            raw[0x80..0x82].copy_from_slice(&self.sb.extra_isize().to_le_bytes());
        }
        put_u32(&mut raw, 0x64, generation);
        let mut inode = Inode::parse(ino, raw)?;
        inode.set_mode(mode);
        inode.set_links(1);
        let now = self.now();
        for (at, extra) in [(0x08, 0x8C), (0x0C, 0x84), (0x10, 0x88)] {
            inode.set_time(at, Some(extra), now);
        }
        if inode.fits(0x98) {
            inode.set_time(0x90, Some(0x94), now);
        }
        inode.set_flags(EXTENTS_FL);
        extent::write_leaf(inode.block_mut(), ROOT_ENTRIES, &[]);
        Ok(inode)
    }

    fn inc_links(&self, inode: &mut Inode) -> Result<()> {
        let n = inode.links();
        if inode.kind() == FileKind::Directory && (n == 1 || n >= LINK_MAX) {
            if !self.sb.dir_nlink() {
                return Err(Ext4Error::NoSpace);
            }
            inode.set_links(1);
        } else {
            inode.set_links(n + 1);
        }
        Ok(())
    }

    fn dec_dir_links(&self, inode: &mut Inode) {
        let n = inode.links();
        if n > 2 {
            inode.set_links(n - 1);
        }
    }

    fn csum_dir_block(&self, dir: &Inode, block: &mut [u8]) -> Result<()> {
        if let Some(seed) = self.sb.csum_seed {
            dir::ensure_tail(block)?;
            dir::seal(block, dir.csum_seed(seed));
        }
        Ok(())
    }

    fn usable(&self) -> usize {
        self.sb.block_size as usize
            - if self.sb.metadata_csum() {
                dir::TAIL
            } else {
                0
            }
    }

    /// Hashed directories get no index updates here, so they become linear ones.
    fn unindex(&self, tx: &mut Transaction, dir: &mut Inode, map: &Mapping) -> Result<()> {
        if dir.flags() & INDEX_FL == 0 {
            return Ok(());
        }
        let bs = self.sb.block_size as usize;
        let csum = self.sb.metadata_csum();
        let mut block = vec![0u8; bs];
        for e in map.extents.iter().filter(|e| !e.unwritten) {
            for i in 0..e.len {
                let p = e.phys + i as u64;
                tx.read(self, p, &mut block)?;
                let records = dir::records(&block)?;
                if e.logical + i == 0 {
                    let dotdot = records
                        .get(1)
                        .ok_or(Ext4Error::Corrupt("bad hashed directory root"))?;
                    let end = dotdot.off + dir::needed(dotdot.name_len);
                    block[end..].fill(0);
                    let len = self.usable() - dotdot.off;
                    block[dotdot.off + 4..dotdot.off + 6]
                        .copy_from_slice(&(len as u16).to_le_bytes());
                    if csum {
                        dir::set_tail(&mut block);
                    }
                } else if records.len() == 1 && records[0].inode == 0 {
                    dir::init_block(&mut block, csum);
                } else {
                    continue;
                }
                self.csum_dir_block(dir, &mut block)?;
                tx.block_mut(self, p)?.copy_from_slice(&block);
            }
        }
        dir.set_flags(dir.flags() & !INDEX_FL);
        Ok(())
    }

    /// Calls `f` on each block of a directory, as this transaction sees it, until it returns true.
    fn scan_dir_tx(
        &self,
        tx: &Transaction,
        map: &Mapping,
        mut f: impl FnMut(u64, &[u8]) -> Result<bool>,
    ) -> Result<bool> {
        let mut block = vec![0u8; self.sb.block_size as usize];
        for e in map.extents.iter().filter(|e| !e.unwritten) {
            for i in 0..e.len as u64 {
                tx.read(self, e.phys + i, &mut block)?;
                if f(e.phys + i, &block)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn dir_find(&self, tx: &Transaction, dir: &Inode, name: &[u8]) -> Result<Option<u32>> {
        let map = self.load_map(tx, dir)?;
        let mut found = None;
        self.scan_dir_tx(tx, &map, |_, block| {
            found = dir::find(block, name)?.map(|r| r.inode);
            Ok(found.is_some())
        })?;
        Ok(found)
    }

    fn dir_is_empty(&self, tx: &Transaction, dir: &Inode) -> Result<bool> {
        let map = self.load_map(tx, dir)?;
        let busy = self.scan_dir_tx(tx, &map, |_, block| {
            Ok(dir::records(block)?
                .iter()
                .any(|r| r.inode != 0 && !matches!(r.name(block), b"." | b"..")))
        })?;
        Ok(!busy)
    }

    fn dir_add(
        &self,
        tx: &mut Transaction,
        dir: &mut Inode,
        name: &[u8],
        ino: u32,
        ftype: u8,
    ) -> Result<()> {
        let ftype = if self.sb.filetype() { ftype } else { 0 };
        let mut map = self.load_map(tx, dir)?;
        self.unindex(tx, dir, &map)?;

        let usable = self.usable();
        let mut placed = None;
        self.scan_dir_tx(tx, &map, |p, block| {
            let mut copy = block.to_vec();
            if self.sb.metadata_csum() && dir::ensure_tail(&mut copy).is_err() {
                return Ok(false);
            }
            if dir::insert(&mut copy, usable, ino, name, ftype)? {
                placed = Some((p, copy));
                return Ok(true);
            }
            Ok(false)
        })?;

        if let Some((p, mut block)) = placed {
            self.csum_dir_block(dir, &mut block)?;
            tx.block_mut(self, p)?.copy_from_slice(&block);
            return Ok(());
        }

        let bs = self.bs();
        let lblk = u32::try_from(dir.size() / bs).map_err(|_| Ext4Error::NoSpace)?;
        let p = self.alloc_block(tx, self.goal(dir, &map, lblk))?;
        let mut block = vec![0u8; bs as usize];
        dir::init_block(&mut block, self.sb.metadata_csum());
        dir::insert(&mut block, usable, ino, name, ftype)?;
        self.csum_dir_block(dir, &mut block)?;
        tx.new_block(self, p).copy_from_slice(&block);

        extent::insert(&mut map.extents, lblk, p);
        map.dirty = true;
        self.add_blocks(dir, 1);
        self.store_map(tx, dir, &mut map)?;
        dir.set_size(dir.size() + bs);
        Ok(())
    }

    fn dir_remove(&self, tx: &mut Transaction, dir: &mut Inode, name: &[u8]) -> Result<u32> {
        let map = self.load_map(tx, dir)?;
        self.unindex(tx, dir, &map)?;
        let mut removed = None;
        self.scan_dir_tx(tx, &map, |p, block| {
            let mut copy = block.to_vec();
            Ok(match dir::remove(&mut copy, name)? {
                Some(ino) => {
                    removed = Some((p, copy, ino));
                    true
                }
                None => false,
            })
        })?;
        let (p, mut block, ino) = removed.ok_or(Ext4Error::NotFound)?;
        self.csum_dir_block(dir, &mut block)?;
        tx.block_mut(self, p)?.copy_from_slice(&block);
        Ok(ino)
    }

    /// Points the `..` entry of `dir` at `parent`.
    fn set_dotdot(&self, tx: &mut Transaction, dir: &mut Inode, parent: u32) -> Result<()> {
        let map = self.load_map(tx, dir)?;
        self.unindex(tx, dir, &map)?;
        let p = extent::find(&map.extents, 0)
            .filter(|&(_, unwritten)| !unwritten)
            .ok_or(Ext4Error::Corrupt("directory without blocks"))?
            .0;
        let mut block = vec![0u8; self.sb.block_size as usize];
        tx.read(self, p, &mut block)?;
        let dotdot = dir::find(&block, b"..")?.ok_or(Ext4Error::Corrupt("directory without .."))?;
        put_u32(&mut block, dotdot.off, parent);
        self.csum_dir_block(dir, &mut block)?;
        tx.block_mut(self, p)?.copy_from_slice(&block);
        Ok(())
    }

    fn parent_of(&self, tx: &Transaction, dir: &Inode) -> Result<u32> {
        self.dir_find(tx, dir, b"..")?
            .ok_or(Ext4Error::Corrupt("directory without .."))
    }

    /// Creates `name` in `parent`; returns the new inode number.
    pub fn create(
        &self,
        parent: u32,
        name: &[u8],
        node: NewNode,
        perm: u16,
        owner: Owner,
    ) -> Result<u32> {
        check_name(name)?;
        if let NewNode::Symlink(target) = node
            && (target.is_empty()
                || target.len() > MAX_SYMLINK_LEN.min(self.sb.block_size as usize))
        {
            return Err(Ext4Error::InvalidArgument);
        }
        self.update(|tx| {
            let mut dir = self.tx_inode(tx, parent)?;
            check_dir(&dir)?;
            if self.dir_find(tx, &dir, name)?.is_some() {
                return Err(Ext4Error::AlreadyExists);
            }

            let kind = match node {
                NewNode::File => S_IFREG,
                NewNode::Directory => S_IFDIR,
                NewNode::Symlink(_) => S_IFLNK,
            };
            let group = ((parent - 1) / self.sb.inodes_per_group) as u64;
            let ino = self.alloc_inode(tx, group, kind == S_IFDIR)?;
            let mut inode = self.new_inode(tx, ino, kind | (perm & 0o7777))?;
            inode.set_owner(owner.uid, owner.gid);

            match node {
                NewNode::File => {}
                NewNode::Directory => {
                    let p = self.alloc_block(tx, self.inode_goal(ino))?;
                    let mut block = vec![0u8; self.sb.block_size as usize];
                    dir::init_block(&mut block, self.sb.metadata_csum());
                    let ftype = if self.sb.filetype() { FT_DIR } else { 0 };
                    dir::insert(&mut block, self.usable(), ino, b".", ftype)?;
                    dir::insert(&mut block, self.usable(), parent, b"..", ftype)?;
                    self.csum_dir_block(&inode, &mut block)?;
                    tx.new_block(self, p).copy_from_slice(&block);

                    let mut map = Mapping {
                        extents: Vec::new(),
                        nodes: Vec::new(),
                        dirty: true,
                    };
                    extent::insert(&mut map.extents, 0, p);
                    self.store_map(tx, &mut inode, &mut map)?;
                    self.add_blocks(&mut inode, 1);
                    inode.set_size(self.bs());
                    inode.set_links(2);
                    self.inc_links(&mut dir)?;
                }
                NewNode::Symlink(target) if target.len() < 60 => {
                    inode.set_flags(0);
                    inode.block_mut().fill(0);
                    inode.block_mut()[..target.len()].copy_from_slice(target);
                    inode.set_size(target.len() as u64);
                }
                NewNode::Symlink(target) => self.write_file(tx, &mut inode, 0, target)?,
            }

            self.dir_add(tx, &mut dir, name, ino, file_type(&inode))?;
            dir.touch(self.now(), true);
            self.put_inode(tx, &mut dir)?;
            self.put_inode(tx, &mut inode)?;
            Ok(ino)
        })
    }

    /// Drops a reference to an extended attribute block.
    fn release_xattr(&self, tx: &mut Transaction, block: u64) -> Result<()> {
        let mut buf = vec![0u8; self.sb.block_size as usize];
        tx.read(self, block, &mut buf)?;
        if u32_at(&buf, 0) != XATTR_MAGIC {
            return Err(Ext4Error::Corrupt("bad extended attribute block"));
        }
        let refs = u32_at(&buf, 4);
        if refs > 1 {
            put_u32(&mut buf, 4, refs - 1);
            if let Some(seed) = self.sb.csum_seed {
                put_u32(&mut buf, 0x10, 0);
                let c = crc32c(crc32c(seed, &block.to_le_bytes()), &buf);
                put_u32(&mut buf, 0x10, c);
            }
            tx.block_mut(self, block)?.copy_from_slice(&buf);
            return Ok(());
        }
        tx.blocks.remove(&block);
        self.free_blocks(tx, block, 1)
    }

    /// Frees everything an inode owns, and the inode itself.
    fn release(&self, tx: &mut Transaction, inode: &mut Inode) -> Result<()> {
        let fast = inode.is_fast_symlink(self.sb.block_size, self.sb.huge_file());
        if inode.uses_extents() {
            let map = self.load_map(tx, inode)?;
            for e in &map.extents {
                self.free_blocks(tx, e.phys, e.len as u64)?;
            }
            for &b in &map.nodes {
                tx.blocks.remove(&b);
                self.free_blocks(tx, b, 1)?;
            }
        } else if !fast && !inode.is_inline() && inode.block().iter().any(|&b| b != 0) {
            return Err(Ext4Error::Unsupported("file without extents"));
        }
        if inode.file_acl() != 0 {
            self.release_xattr(tx, inode.file_acl())?;
            inode.set_file_acl(0);
        }

        let is_dir = inode.kind() == FileKind::Directory;
        inode.set_links(0);
        inode.set_size(0);
        inode.clear_blocks();
        inode.set_dtime(self.now());
        if inode.uses_extents() {
            extent::write_leaf(inode.block_mut(), ROOT_ENTRIES, &[]);
        }
        self.free_inode(tx, inode.ino, is_dir)
    }

    /// Removes `name` from `parent`; a directory must be empty.
    pub fn unlink(&self, parent: u32, name: &[u8]) -> Result<()> {
        check_name(name)?;
        self.update(|tx| {
            let mut dir = self.tx_inode(tx, parent)?;
            check_dir(&dir)?;
            let ino = self.dir_find(tx, &dir, name)?.ok_or(Ext4Error::NotFound)?;
            self.remove_entry(tx, &mut dir, name, ino)?;
            dir.touch(self.now(), true);
            self.put_inode(tx, &mut dir)
        })
    }

    /// Takes `name`, which leads to `ino`, out of `dir`. The caller stores `dir`.
    fn remove_entry(
        &self,
        tx: &mut Transaction,
        dir: &mut Inode,
        name: &[u8],
        ino: u32,
    ) -> Result<()> {
        let mut inode = self.tx_inode(tx, ino)?;
        let is_dir = inode.kind() == FileKind::Directory;
        if is_dir && !self.dir_is_empty(tx, &inode)? {
            return Err(Ext4Error::NotEmpty);
        }

        self.dir_remove(tx, dir, name)?;
        if is_dir {
            self.dec_dir_links(dir);
            inode.set_links(0);
        } else {
            inode.set_links(inode.links().saturating_sub(1));
        }
        if inode.links() == 0 && self.is_open(ino) {
            self.add_orphan(tx, &mut inode)?;
            inode.touch(self.now(), false);
        } else if inode.links() == 0 {
            self.release(tx, &mut inode)?;
        } else {
            inode.touch(self.now(), false);
        }
        self.put_inode(tx, &mut inode)
    }

    /// Moves an entry, replacing a file or an empty directory already there.
    pub fn rename(
        &self,
        old_parent: u32,
        old_name: &[u8],
        new_parent: u32,
        new_name: &[u8],
    ) -> Result<()> {
        check_name(old_name)?;
        check_name(new_name)?;
        if old_parent == new_parent && old_name == new_name {
            return Ok(());
        }
        self.update(|tx| {
            let mut old_dir = self.tx_inode(tx, old_parent)?;
            check_dir(&old_dir)?;
            let ino = self
                .dir_find(tx, &old_dir, old_name)?
                .ok_or(Ext4Error::NotFound)?;
            let mut new_dir = match old_parent == new_parent {
                true => None,
                false => Some(self.tx_inode(tx, new_parent)?),
            };
            let target = new_dir.as_ref().unwrap_or(&old_dir);
            check_dir(target)?;
            if let Some(existing) = self.dir_find(tx, target, new_name)? {
                if existing == ino {
                    return Ok(());
                }
                let is_dir = |inode: Inode| inode.kind() == FileKind::Directory;
                match (
                    is_dir(self.tx_inode(tx, ino)?),
                    is_dir(self.tx_inode(tx, existing)?),
                ) {
                    (false, true) => return Err(Ext4Error::IsADirectory),
                    (true, false) => return Err(Ext4Error::NotADirectory),
                    _ => {}
                }
                let dir = new_dir.as_mut().unwrap_or(&mut old_dir);
                self.remove_entry(tx, dir, new_name, existing)?;
            }

            let mut inode = self.tx_inode(tx, ino)?;
            let moves_dir = inode.kind() == FileKind::Directory && new_dir.is_some();
            if moves_dir {
                // A directory can't move inside itself.
                let mut cur = new_dir.clone().unwrap();
                while cur.ino != ROOT_INODE {
                    if cur.ino == ino {
                        return Err(Ext4Error::InvalidArgument);
                    }
                    let up = self.parent_of(tx, &cur)?;
                    cur = self.tx_inode(tx, up)?;
                }
            }

            let ftype = file_type(&inode);
            match new_dir.as_mut() {
                Some(dir) => self.dir_add(tx, dir, new_name, ino, ftype)?,
                None => self.dir_add(tx, &mut old_dir, new_name, ino, ftype)?,
            }
            self.dir_remove(tx, &mut old_dir, old_name)?;

            let now = self.now();
            if let Some(dir) = new_dir.as_mut() {
                if moves_dir {
                    self.set_dotdot(tx, &mut inode, new_parent)?;
                    self.dec_dir_links(&mut old_dir);
                    self.inc_links(dir)?;
                }
                dir.touch(now, true);
                self.put_inode(tx, dir)?;
            }
            old_dir.touch(now, true);
            self.put_inode(tx, &mut old_dir)?;
            inode.touch(now, false);
            self.put_inode(tx, &mut inode)
        })
    }
}
