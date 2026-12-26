use alloc::{vec, vec::Vec};

use fsp::Result;
use spin::Mutex;

use crate::BlockDevice;

const PAGE_SIZE: usize = 4096;
/// The most pages read from the disk at once.
const MAX_RUN: usize = 16;

/// A disk that keeps the pages read lately in memory. Writes go straight to the disk, so
/// their order and `flush` mean the same as without the cache.
pub struct Cached<D> {
    disk: D,
    blocks_per_page: u64,
    page_size: usize,
    /// Held for a whole transfer, or a read during a write could cache old data. Holds the
    /// buffer for reading pages.
    transfer: Mutex<Vec<u8>>,
    /// Only locked through `with_pages`, for short.
    pages: Mutex<Pages>,
}

/// Interrupts stay off with the pages locked, so that `shrink` finds them locked only when
/// the task that needs memory is the one that locked them.
#[cfg(not(test))]
use x86_64::instructions::interrupts::without_interrupts;

#[cfg(test)]
fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    f()
}

impl<D: BlockDevice> Cached<D> {
    /// Caches up to `capacity` bytes of `disk`.
    pub fn new(disk: D, capacity: usize) -> Self {
        let blocks_per_page = (PAGE_SIZE / disk.block_size()).max(1);
        let page_size = blocks_per_page * disk.block_size();
        Self {
            disk,
            blocks_per_page: blocks_per_page as u64,
            page_size,
            transfer: Mutex::new(vec![0; MAX_RUN * page_size]),
            pages: Mutex::new(Pages::new(capacity / page_size, page_size)),
        }
    }

    /// Frees at least `bytes` of cached pages, or all of them if they are fewer. Returns how
    /// much it freed, which is 0 when called while the cache itself needs memory.
    pub fn shrink(&self, bytes: usize) -> usize {
        without_interrupts(|| {
            let Some(mut pages) = self.pages.try_lock() else {
                return 0;
            };
            let mut freed = 0;
            while freed < bytes && pages.evict() {
                freed += self.page_size;
            }
            freed
        })
    }

    fn with_pages<R>(&self, f: impl FnOnce(&mut Pages) -> R) -> R {
        without_interrupts(|| f(&mut self.pages.lock()))
    }

    /// Returns whether a transfer is whole blocks inside the disk. The disk refuses others.
    fn is_valid(&self, first: u64, len: usize) -> bool {
        let block_size = self.disk.block_size();
        len.is_multiple_of(block_size)
            && first
                .checked_add((len / block_size) as u64)
                .is_some_and(|end| end <= self.disk.block_count())
    }

    /// Returns the page that holds the block `first`, and where in it.
    fn locate(&self, first: u64) -> (u64, usize) {
        let skip = (first % self.blocks_per_page) as usize * self.disk.block_size();
        (first / self.blocks_per_page, skip)
    }

    /// Reads and caches pages from `page` on, as many as fit in `run` without reading a cached
    /// one again. Returns their data. The last page of the disk may be shorter.
    fn read_missing<'a>(&self, page: u64, run: &'a mut [u8]) -> Result<&'a [u8]> {
        let wanted = run.len().div_ceil(self.page_size) as u64;
        let count = 1 + self.with_pages(|pages| {
            (page + 1..page + wanted)
                .take_while(|&next| !pages.contains(next))
                .count() as u64
        });
        let first = page * self.blocks_per_page;
        let end = ((page + count) * self.blocks_per_page).min(self.disk.block_count());
        let run = &mut run[..(end - first) as usize * self.disk.block_size()];
        self.disk.read_blocks(first, run)?;
        for (page, data) in (page..).zip(run.chunks(self.page_size)) {
            self.with_pages(|pages| pages.insert(page, data));
        }
        Ok(run)
    }
}

impl<D: BlockDevice> BlockDevice for Cached<D> {
    fn block_size(&self) -> usize {
        self.disk.block_size()
    }

    fn block_count(&self) -> u64 {
        self.disk.block_count()
    }

    fn read_only(&self) -> bool {
        self.disk.read_only()
    }

    fn read_blocks(&self, first: u64, buf: &mut [u8]) -> Result<()> {
        if !self.is_valid(first, buf.len()) {
            return self.disk.read_blocks(first, buf);
        }
        let mut run = self.transfer.lock();
        let (mut page, mut skip) = self.locate(first);
        let mut done = 0;
        while done < buf.len() {
            let rest = &mut buf[done..];
            let cached = self.with_pages(|pages| {
                let data = &pages.get(page)?[skip..];
                let len = data.len().min(rest.len());
                rest[..len].copy_from_slice(&data[..len]);
                Some(len)
            });
            done += match cached {
                Some(len) => {
                    page += 1;
                    len
                }
                None => {
                    let wanted = (skip + rest.len()).next_multiple_of(self.page_size);
                    let wanted = wanted.min(run.len());
                    let data = self.read_missing(page, &mut run[..wanted])?;
                    page += data.len().div_ceil(self.page_size) as u64;
                    let data = &data[skip..];
                    let len = data.len().min(rest.len());
                    rest[..len].copy_from_slice(&data[..len]);
                    len
                }
            };
            skip = 0;
        }
        Ok(())
    }

    fn write_blocks(&self, first: u64, buf: &[u8]) -> Result<()> {
        if !self.is_valid(first, buf.len()) {
            return self.disk.write_blocks(first, buf);
        }
        let _transfer = self.transfer.lock();
        let written = self.disk.write_blocks(first, buf);

        let (mut page, mut skip) = self.locate(first);
        let mut rest = buf;
        while !rest.is_empty() {
            let (data, left) = rest.split_at(rest.len().min(self.page_size - skip));
            self.with_pages(|pages| match written {
                Ok(()) => pages.update(page, skip, data),
                // Part of it may have reached the disk.
                Err(_) => pages.remove(page),
            });
            rest = left;
            page += 1;
            skip = 0;
        }
        written
    }

    fn flush(&self) -> Result<()> {
        self.disk.flush()
    }
}

/// Ends a chain of slots.
const NONE: u32 = u32::MAX;

struct Slot {
    page: u64,
    /// Always has the capacity of a whole page, so it can be reused for any other.
    data: Vec<u8>,
    /// Read again since the hand last passed.
    used: bool,
    /// The next slot in the same bucket.
    next: u32,
}

/// The cached pages, in a hash table. A hand goes around them to find one to replace, sparing
/// once those that were used again.
///
/// Only the data of a page is allocated after `new`, and going without it is not an error.
struct Pages {
    slots: Vec<Slot>,
    buckets: Vec<u32>,
    hand: usize,
    page_size: usize,
}

impl Pages {
    fn new(capacity: usize, page_size: usize) -> Self {
        Self {
            slots: Vec::with_capacity(capacity),
            buckets: vec![NONE; capacity],
            hand: 0,
            page_size,
        }
    }

    fn capacity(&self) -> usize {
        self.buckets.len()
    }

    fn bucket(&self, page: u64) -> usize {
        (page % self.capacity() as u64) as usize
    }

    fn find(&self, page: u64) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        let mut at = self.buckets[self.bucket(page)];
        while let Some(slot) = self.slots.get(at as usize) {
            if slot.page == page {
                return Some(at as usize);
            }
            at = slot.next;
        }
        None
    }

    /// Puts the slot `at` in the bucket of its page.
    fn link(&mut self, at: usize) {
        let bucket = self.bucket(self.slots[at].page);
        self.slots[at].next = self.buckets[bucket];
        self.buckets[bucket] = at as u32;
    }

    fn unlink(&mut self, at: usize) {
        let bucket = self.bucket(self.slots[at].page);
        let next = self.slots[at].next;
        if self.buckets[bucket] == at as u32 {
            self.buckets[bucket] = next;
            return;
        }
        let mut before = self.buckets[bucket] as usize;
        while self.slots[before].next != at as u32 {
            before = self.slots[before].next as usize;
        }
        self.slots[before].next = next;
    }

    fn contains(&self, page: u64) -> bool {
        self.find(page).is_some()
    }

    fn get(&mut self, page: u64) -> Option<&[u8]> {
        let at = self.find(page)?;
        self.slots[at].used = true;
        Some(&self.slots[at].data)
    }

    /// Adds a page that is not cached, replacing another if there is no room.
    fn insert(&mut self, page: u64, data: &[u8]) {
        let at = match self.new_buffer() {
            Some(data) => {
                self.slots.push(Slot {
                    page,
                    data,
                    used: false,
                    next: NONE,
                });
                self.slots.len() - 1
            }
            None => {
                let Some(at) = self.choose() else {
                    return;
                };
                self.unlink(at);
                at
            }
        };
        let slot = &mut self.slots[at];
        slot.page = page;
        slot.data.clear();
        slot.data.extend_from_slice(data);
        self.link(at);
    }

    /// Returns the memory for one more page, unless the cache or the memory is full.
    fn new_buffer(&self) -> Option<Vec<u8>> {
        if self.slots.len() == self.capacity() {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(self.page_size).ok()?;
        Some(data)
    }

    /// Returns the slot to replace, or `None` if there are none.
    fn choose(&mut self) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        loop {
            let at = self.hand % self.slots.len();
            self.hand = at + 1;
            if !core::mem::take(&mut self.slots[at].used) {
                return Some(at);
            }
        }
    }

    /// Frees the page that would be replaced next. Returns false if there are none.
    fn evict(&mut self) -> bool {
        let at = self.choose();
        if let Some(at) = at {
            self.remove_slot(at);
        }
        at.is_some()
    }

    fn update(&mut self, page: u64, skip: usize, data: &[u8]) {
        if let Some(at) = self.find(page) {
            self.slots[at].data[skip..skip + data.len()].copy_from_slice(data);
        }
    }

    fn remove(&mut self, page: u64) {
        if let Some(at) = self.find(page) {
            self.remove_slot(at);
        }
    }

    /// The last slot takes the place of the one removed.
    fn remove_slot(&mut self, at: usize) {
        self.unlink(at);
        let last = self.slots.len() - 1;
        if at != last {
            self.unlink(last);
        }
        self.slots.swap_remove(at);
        if at != last {
            self.link(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsp::FileSystemError;

    const SECTOR: usize = 512;

    struct Disk {
        data: Mutex<Vec<u8>>,
        /// First sector and number of sectors of each read.
        reads: Mutex<Vec<(u64, usize)>>,
        /// Writes only their first sector, then fails.
        failing: Mutex<bool>,
    }

    impl BlockDevice for Disk {
        fn block_size(&self) -> usize {
            SECTOR
        }

        fn block_count(&self) -> u64 {
            (self.data.lock().len() / SECTOR) as u64
        }

        fn read_blocks(&self, first: u64, buf: &mut [u8]) -> Result<()> {
            let at = first as usize * SECTOR;
            let data = self.data.lock();
            let data = data
                .get(at..at + buf.len())
                .ok_or(FileSystemError::OutOfBounds)?;
            buf.copy_from_slice(data);
            self.reads.lock().push((first, buf.len() / SECTOR));
            Ok(())
        }

        fn write_blocks(&self, first: u64, buf: &[u8]) -> Result<()> {
            let at = first as usize * SECTOR;
            let failing = *self.failing.lock();
            let buf = if failing { &buf[..SECTOR] } else { buf };
            self.data.lock()[at..at + buf.len()].copy_from_slice(buf);
            match failing {
                true => Err(FileSystemError::IoError),
                false => Ok(()),
            }
        }

        fn flush(&self) -> Result<()> {
            Ok(())
        }
    }

    /// A disk whose bytes differ between sectors, cached in up to `pages` pages.
    fn cached(sectors: usize, pages: usize) -> Cached<Disk> {
        let data = (0..sectors * SECTOR)
            .map(|i| (i / SECTOR * 7 + i % 251) as u8)
            .collect();
        let disk = Disk {
            data: Mutex::new(data),
            reads: Mutex::new(Vec::new()),
            failing: Mutex::new(false),
        };
        Cached::new(disk, pages * PAGE_SIZE)
    }

    /// Reads through the cache and checks the result against the disk.
    fn read(cache: &Cached<Disk>, first: u64, sectors: usize) {
        let mut buf = vec![0; sectors * SECTOR];
        cache.read_blocks(first, &mut buf).unwrap();
        let at = first as usize * SECTOR;
        assert!(buf == cache.disk.data.lock()[at..at + buf.len()]);
    }

    fn reads(cache: &Cached<Disk>) -> Vec<(u64, usize)> {
        core::mem::take(&mut cache.disk.reads.lock())
    }

    #[test]
    fn reads_whole_pages_once() {
        let cache = cached(64, 8);
        read(&cache, 3, 1);
        read(&cache, 0, 8);
        assert_eq!(reads(&cache), [(0, 8)]);
    }

    #[test]
    fn joins_missing_pages_and_skips_cached_ones() {
        let cache = cached(64, 8);
        read(&cache, 16, 1);
        assert_eq!(reads(&cache), [(16, 8)]);
        read(&cache, 2, 40);
        assert_eq!(reads(&cache), [(0, 16), (24, 24)]);
        read(&cache, 2, 40);
        assert_eq!(reads(&cache), []);
    }

    #[test]
    fn handles_the_short_last_page() {
        let cache = cached(19, 8);
        read(&cache, 17, 2);
        read(&cache, 0, 19);
        assert_eq!(reads(&cache), [(16, 3), (0, 16)]);
        let mut buf = [0; SECTOR];
        assert!(cache.read_blocks(19, &mut buf).is_err());
    }

    #[test]
    fn keeps_within_its_capacity_and_spares_used_pages() {
        let cache = cached(256, 2);
        read(&cache, 0, 1);
        read(&cache, 0, 1);
        read(&cache, 8, 1);
        read(&cache, 16, 1);
        reads(&cache);
        read(&cache, 0, 1);
        assert_eq!(reads(&cache), []);
        assert_eq!(cache.pages.lock().slots.len(), 2);
        read(&cache, 0, 256);
        assert_eq!(cache.pages.lock().slots.len(), 2);
    }

    #[test]
    fn writes_reach_the_disk_and_the_cache() {
        let cache = cached(64, 8);
        read(&cache, 0, 16);
        reads(&cache);
        cache.write_blocks(5, &[0xAA; 6 * SECTOR]).unwrap();
        assert_eq!(cache.disk.data.lock()[5 * SECTOR], 0xAA);
        read(&cache, 0, 16);
        assert_eq!(reads(&cache), []);
    }

    #[test]
    fn a_failed_write_drops_its_pages() {
        let cache = cached(64, 8);
        read(&cache, 0, 24);
        reads(&cache);
        *cache.disk.failing.lock() = true;
        assert!(cache.write_blocks(6, &[0xAA; 4 * SECTOR]).is_err());
        read(&cache, 0, 24);
        assert_eq!(reads(&cache), [(0, 16)]);
    }

    #[test]
    fn works_without_room_for_any_page() {
        let cache = cached(64, 0);
        read(&cache, 1, 20);
        read(&cache, 1, 20);
        assert_eq!(reads(&cache), [(0, 24), (0, 24)]);
    }

    #[test]
    fn shrinks_and_grows_again() {
        let cache = cached(64, 8);
        read(&cache, 0, 64);
        assert_eq!(cache.shrink(3 * PAGE_SIZE - 1), 3 * PAGE_SIZE);
        assert_eq!(cache.pages.lock().slots.len(), 5);
        read(&cache, 0, 64);
        assert_eq!(cache.shrink(usize::MAX), 8 * PAGE_SIZE);
        assert_eq!(cache.shrink(1), 0);
        reads(&cache);
        read(&cache, 0, 64);
        assert_eq!(reads(&cache), [(0, 64)]);
        read(&cache, 0, 64);
        assert_eq!(reads(&cache), []);
    }

    #[test]
    fn does_not_shrink_while_in_use() {
        let cache = cached(64, 8);
        read(&cache, 0, 64);
        let freed = cache.with_pages(|_| cache.shrink(1));
        assert_eq!(freed, 0);
    }

    #[test]
    fn random_transfers_match_the_disk() {
        let cache = cached(1021, 13);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = |limit: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % limit
        };
        for i in 0..20_000 {
            let first = rand(1021);
            let sectors = (rand(150) + 1).min(1021 - first) as usize;
            match rand(8) {
                0..=4 => read(&cache, first, sectors),
                5 | 6 => {
                    *cache.disk.failing.lock() = rand(4) == 0;
                    let _ = cache.write_blocks(first, &vec![i as u8; sectors * SECTOR]);
                }
                _ => {
                    cache.shrink(rand(20) as usize * PAGE_SIZE);
                }
            }
            let pages = cache.pages.lock();
            assert!(pages.slots.len() <= 13);
            assert!((0..pages.slots.len()).all(|at| pages.find(pages.slots[at].page) == Some(at)));
        }
    }
}
