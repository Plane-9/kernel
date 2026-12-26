//! Buddy page allocator: owns every usable physical frame.
//!
//! Free blocks are `2^order` frames, aligned to their size, kept in one list
//! per order. Freeing a block merges it with its buddy while the buddy is free.
//! Per-frame metadata lives in one array carved out of physical memory at boot,
//! and frames are reached through the bootloader's physical memory mapping.

use bootloader_api::info::{MemoryRegion, MemoryRegionKind};
use spin::{Mutex, Once};
use x86_64::{
    PhysAddr, VirtAddr,
    instructions::interrupts::without_interrupts,
    structures::paging::{FrameAllocator, PhysFrame, Size4KiB},
};

use crate::heap::Slabs;

pub const PAGE_SIZE: u64 = 4096;
/// Largest block: 2^18 frames, 1 GiB.
pub const MAX_ORDER: usize = 18;

pub(crate) const NIL: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum State {
    /// Not usable RAM, or holds the metadata array.
    Reserved,
    /// Allocated, or inside a larger free block.
    Used,
    /// Head of a free block of `order`.
    Free,
    /// A slab page of size class `order`.
    Slab,
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct PageMeta {
    pub next: u32,
    pub prev: u32,
    /// Slab: index of the first free object.
    pub free: u16,
    /// Slab: objects handed out.
    pub inuse: u16,
    pub state: State,
    pub order: u8,
}

impl PageMeta {
    const RESERVED: Self = Self {
        next: NIL,
        prev: NIL,
        free: 0,
        inuse: 0,
        state: State::Reserved,
        order: 0,
    };
}

pub(crate) fn link(meta: &mut [PageMeta], head: &mut u32, pfn: u32) {
    meta[pfn as usize].prev = NIL;
    meta[pfn as usize].next = *head;
    if *head != NIL {
        meta[*head as usize].prev = pfn;
    }
    *head = pfn;
}

pub(crate) fn unlink(meta: &mut [PageMeta], head: &mut u32, pfn: u32) {
    let PageMeta { next, prev, .. } = meta[pfn as usize];
    if prev == NIL {
        *head = next;
    } else {
        meta[prev as usize].next = next;
    }
    if next != NIL {
        meta[next as usize].prev = prev;
    }
}

fn log2_ceil(n: u64) -> usize {
    (u64::BITS - n.saturating_sub(1).leading_zeros()) as usize
}

pub(crate) struct Pages {
    pub meta: &'static mut [PageMeta],
    heads: [u32; MAX_ORDER + 1],
    offset: u64,
    free: usize,
    total: usize,
}

impl Pages {
    /// `offset` is the virtual address of physical frame 0.
    fn new(meta: &'static mut [PageMeta], offset: u64) -> Self {
        Self {
            meta,
            heads: [NIL; MAX_ORDER + 1],
            offset,
            free: 0,
            total: 0,
        }
    }

    fn add(&mut self, pfn: u32, count: u32) {
        for m in &mut self.meta[pfn as usize..(pfn + count) as usize] {
            assert_eq!(m.state, State::Reserved, "memory region added twice");
            m.state = State::Used;
        }
        self.total += count as usize;
        self.free_range(pfn, count);
    }

    pub fn virt(&self, pfn: u32) -> *mut u8 {
        (self.offset + pfn as u64 * PAGE_SIZE) as *mut u8
    }

    pub fn pfn_of(&self, ptr: *mut u8) -> u32 {
        ((ptr as u64 - self.offset) / PAGE_SIZE) as u32
    }

    pub fn alloc(&mut self, order: usize) -> Option<u32> {
        let mut k = (order..=MAX_ORDER).find(|&k| self.heads[k] != NIL)?;
        let pfn = self.heads[k];
        self.take(pfn, k);
        while k > order {
            k -= 1;
            self.insert(pfn + (1 << k), k);
        }
        self.free -= 1 << order;
        Some(pfn)
    }

    pub fn free(&mut self, mut pfn: u32, mut order: usize) {
        assert_eq!(
            self.meta[pfn as usize].state,
            State::Used,
            "bad free of frame {pfn:#x}"
        );
        self.free += 1 << order;
        while order < MAX_ORDER {
            let buddy = pfn ^ (1 << order);
            match self.meta.get(buddy as usize) {
                Some(b) if b.state == State::Free && b.order as usize == order => {}
                _ => break,
            }
            self.take(buddy, order);
            pfn = pfn.min(buddy);
            order += 1;
        }
        self.insert(pfn, order);
    }

    /// `count` frames, aligned to `2^min_order` frames; the rounding slack is returned.
    pub fn alloc_exact(&mut self, count: u64, min_order: usize) -> Option<u32> {
        let order = log2_ceil(count).max(min_order);
        if order > MAX_ORDER {
            return None;
        }
        let pfn = self.alloc(order)?;
        let count = count as u32;
        self.free_range(pfn + count, (1 << order) - count);
        Some(pfn)
    }

    pub fn free_range(&mut self, mut pfn: u32, mut count: u32) {
        while count > 0 {
            let order = (pfn.trailing_zeros() as usize)
                .min(MAX_ORDER)
                .min(count.ilog2() as usize);
            self.free(pfn, order);
            pfn += 1 << order;
            count -= 1 << order;
        }
    }

    #[cfg(test)]
    pub fn free_count(&self) -> usize {
        self.free
    }

    fn insert(&mut self, pfn: u32, order: usize) {
        let m = &mut self.meta[pfn as usize];
        m.state = State::Free;
        m.order = order as u8;
        link(self.meta, &mut self.heads[order], pfn);
    }

    fn take(&mut self, pfn: u32, order: usize) {
        unlink(self.meta, &mut self.heads[order], pfn);
        self.meta[pfn as usize].state = State::Used;
    }
}

#[cfg_attr(test, allow(dead_code))]
pub(crate) struct Kmem {
    pub pages: Pages,
    pub slabs: Slabs,
}

static KMEM: Mutex<Option<Kmem>> = Mutex::new(None);

/// Runs `f` on the allocator with interrupts off; `None` before `init`.
pub(crate) fn with_kmem<R>(f: impl FnOnce(&mut Kmem) -> R) -> Option<R> {
    without_interrupts(|| KMEM.lock().as_mut().map(f))
}

/// Frees memory that is only kept to go faster. Gets how many bytes are missing, and returns
/// how many it freed.
type Reclaim = fn(usize) -> usize;

static RECLAIM: Once<Reclaim> = Once::new();

/// The least to reclaim at once, so that a full memory does not need it all the time.
const MIN_RECLAIM: u64 = 64;

/// Sets what frees memory when an allocation fails.
///
/// It may be called from any allocation, with interrupts off and locks held, so it must not
/// wait for a lock.
pub fn set_reclaim(reclaim: Reclaim) {
    RECLAIM.call_once(|| reclaim);
}

/// Runs `alloc`, which needs `count` frames, and reclaims memory for as long as it fails.
pub(crate) fn alloc_or_reclaim<R>(
    count: u64,
    mut alloc: impl FnMut(&mut Kmem) -> Option<R>,
) -> Option<R> {
    loop {
        if let Some(found) = with_kmem(&mut alloc)? {
            return Some(found);
        }
        // The frames must also be contiguous, so freeing enough of them may take a few tries.
        let bytes = count.max(MIN_RECLAIM).checked_mul(PAGE_SIZE)?;
        if bytes > stats().1 || RECLAIM.get()?(bytes as usize) == 0 {
            return None;
        }
    }
}

/// Hands every `Usable` region to the page allocator and enables the heap.
///
/// # Safety
///
/// Must be called once. Usable regions must really be unused, and all physical
/// memory must be mapped at `offset`.
pub unsafe fn init(regions: &'static [MemoryRegion], offset: VirtAddr) {
    // Frame 0 is skipped: too easy to confuse with null.
    let usable = || {
        regions
            .iter()
            .filter(|r| r.kind == MemoryRegionKind::Usable)
            .map(|r| (r.start.div_ceil(PAGE_SIZE).max(1), r.end / PAGE_SIZE))
            .filter(|(start, end)| start < end)
    };
    let frames = usable()
        .map(|(_, end)| end)
        .max()
        .expect("no usable memory");
    assert!(frames < NIL as u64, "too much physical memory");

    let meta_frames = (frames * size_of::<PageMeta>() as u64).div_ceil(PAGE_SIZE);
    let (meta_start, _) = usable()
        .find(|(start, end)| end - start >= meta_frames)
        .expect("no room for page metadata");
    let meta = unsafe {
        core::slice::from_raw_parts_mut(
            (offset + meta_start * PAGE_SIZE).as_mut_ptr::<PageMeta>(),
            frames as usize,
        )
    };
    meta.fill(PageMeta::RESERVED);

    let mut pages = Pages::new(meta, offset.as_u64());
    for (mut start, end) in usable() {
        if start == meta_start {
            start += meta_frames;
        }
        if start < end {
            pages.add(start as u32, (end - start) as u32);
        }
    }

    without_interrupts(|| {
        *KMEM.lock() = Some(Kmem {
            pages,
            slabs: Slabs::new(),
        })
    });
}

/// `(free, total)` bytes of physical memory.
pub fn stats() -> (u64, u64) {
    with_kmem(|k| (k.pages.free as u64, k.pages.total as u64)).map_or((0, 0), |(free, total)| {
        (free * PAGE_SIZE, total * PAGE_SIZE)
    })
}

fn frame(pfn: u32) -> PhysFrame {
    PhysFrame::containing_address(PhysAddr::new(pfn as u64 * PAGE_SIZE))
}

/// `2^order` physically contiguous frames, aligned to their size.
pub fn alloc_frames(order: usize) -> Option<PhysFrame> {
    alloc_or_reclaim(1 << order, |k| k.pages.alloc(order)).map(frame)
}

/// # Safety
///
/// `start` must come from `alloc_frames(order)` and no longer be in use.
pub unsafe fn free_frames(start: PhysFrame, order: usize) {
    let pfn = (start.start_address().as_u64() / PAGE_SIZE) as u32;
    with_kmem(|k| k.pages.free(pfn, order)).expect("memory not initialized");
}

/// `FrameAllocator` handle onto the page allocator.
pub struct Frames;

unsafe impl FrameAllocator<Size4KiB> for Frames {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        alloc_frames(0)
    }
}

impl Frames {
    /// # Safety
    ///
    /// The frame must come from this allocator and no longer be mapped or used.
    pub unsafe fn deallocate_frame(&mut self, frame: PhysFrame<Size4KiB>) {
        unsafe { free_frames(frame, 0) }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::{boxed::Box, vec, vec::Vec};

    /// Pages over `count` frames starting at frame 0, backed by real memory.
    pub fn pages(count: u32) -> Pages {
        let layout =
            core::alloc::Layout::from_size_align(count as usize * PAGE_SIZE as usize, 4096)
                .unwrap();
        let base = unsafe { alloc::alloc::alloc(layout) };
        assert!(!base.is_null());
        let meta = Box::leak(vec![PageMeta::RESERVED; count as usize].into_boxed_slice());
        let mut pages = Pages::new(meta, base as u64);
        pages.add(0, count);
        pages
    }

    #[test]
    fn coalesces_back_to_whole_blocks() {
        let mut p = pages(1024);
        assert_eq!(p.free, 1024);
        let frames: Vec<u32> = (0..1024).map(|_| p.alloc(0).unwrap()).collect();
        assert_eq!(p.alloc(0), None);
        for f in frames
            .iter()
            .rev()
            .step_by(2)
            .chain(frames.iter().step_by(2))
        {
            p.free(*f, 0);
        }
        assert_eq!(p.free, 1024);
        assert_eq!(p.alloc(10), Some(0));
    }

    #[test]
    fn exact_allocations_return_the_slack() {
        let mut p = pages(64);
        let a = p.alloc_exact(3, 0).unwrap();
        assert_eq!(p.free, 61);
        let b = p.alloc_exact(5, 3).unwrap();
        assert_eq!(b % 8, 0);
        assert_eq!(p.free, 56);
        p.free_range(a, 3);
        p.free_range(b, 5);
        assert_eq!(p.free, 64);
        assert_eq!(p.alloc(6), Some(0));
    }

    #[test]
    fn random_allocations_never_overlap() {
        let mut p = pages(4096);
        let mut owner = vec![false; 4096];
        let mut live: Vec<(u32, u32)> = Vec::new();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            if live.is_empty() || rand() % 3 != 0 {
                let count = (rand() % 40 + 1) as u32;
                let Some(pfn) = p.alloc_exact(count as u64, 0) else {
                    continue;
                };
                for f in pfn..pfn + count {
                    assert!(!owner[f as usize], "frame {f} handed out twice");
                    owner[f as usize] = true;
                }
                live.push((pfn, count));
            } else {
                let (pfn, count) = live.swap_remove(rand() as usize % live.len());
                owner[pfn as usize..(pfn + count) as usize].fill(false);
                p.free_range(pfn, count);
            }
        }
        for (pfn, count) in live {
            p.free_range(pfn, count);
        }
        assert_eq!(p.free, 4096);
        assert_eq!(p.alloc(12), Some(0));
    }

    #[test]
    #[should_panic(expected = "bad free")]
    fn double_free_panics() {
        let mut p = pages(8);
        let f = p.alloc(1).unwrap();
        p.free(f, 1);
        p.free(f, 1);
    }
}
