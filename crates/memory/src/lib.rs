//! Plane 9 Memory Management
//!
//! This crate defines the memory management system for Plane 9.

#![no_std]
extern crate alloc;

mod dma;
pub mod heap;
pub mod space;

pub use dma::{DMA_PAGES, reserve_dma};

use bootloader_api::info::{MemoryRegion, MemoryRegionKind, MemoryRegions};
use x86_64::{
    PhysAddr, VirtAddr,
    instructions::interrupts::without_interrupts,
    registers::control::Cr3,
    structures::paging::{
        FrameAllocator, Mapper, OffsetPageTable, Page, PageSize, PageTable, PageTableFlags,
        PhysFrame, Size4KiB, Translate,
    },
};

pub unsafe fn init(physical_memory_offset: VirtAddr) -> OffsetPageTable<'static> {
    unsafe {
        let level_4_table = active_lavel_4_table(physical_memory_offset);
        OffsetPageTable::new(level_4_table, physical_memory_offset)
    }
}

unsafe fn active_lavel_4_table(physical_memory_offset: VirtAddr) -> &'static mut PageTable {
    let (level_4_table_frame, _) = Cr3::read();

    let phys = level_4_table_frame.start_address();
    let virt = physical_memory_offset + phys.as_u64();
    let page_table_ptr: *mut PageTable = virt.as_mut_ptr();

    unsafe { &mut *page_table_ptr }
}

/// A `FrameAllocator` that hands out the usable frames reported by the bootloader.
///
/// Frames are returned from the free list first, then in ascending physical
/// address order through each `Usable` region of the memory map.
pub struct BootInfoFrameAllocator {
    memory_regions: &'static [MemoryRegion],
    /// Index into `memory_regions` of the region currently being consumed.
    region: usize,
    /// Physical address of the next frame to hand out within that region.
    next_addr: u64,
    free_head: Option<PhysFrame<Size4KiB>>,
    offset: VirtAddr,
}

impl BootInfoFrameAllocator {
    /// Create a FrameAllocator from the passed memory map.
    ///
    /// # Safety
    ///
    /// The caller must guarantee that the passed memory map is valid. The main
    /// requirement is that all frames that are marked as `Usable` in it are
    /// really unused. This must also be called only once, otherwise the same
    /// frames would be handed out twice.
    pub unsafe fn init(memory_regions: &'static MemoryRegions, offset: VirtAddr) -> Self {
        BootInfoFrameAllocator {
            memory_regions,
            region: 0,
            next_addr: 0,
            free_head: None,
            offset,
        }
    }

    /// Return a uniquely owned frame to the allocator.
    ///
    /// # Safety
    ///
    /// The frame must have been allocated by this allocator and must no longer
    /// be mapped or otherwise accessed.
    pub(crate) unsafe fn deallocate_frame(&mut self, frame: PhysFrame<Size4KiB>) {
        let start = frame.start_address().as_u64();
        let end = start
            .checked_add(Size4KiB::SIZE)
            .expect("frame address overflow");
        assert!(
            self.memory_regions.iter().any(|region| {
                region.kind == MemoryRegionKind::Usable
                    && region.start <= start
                    && end <= region.end
            }),
            "attempted to free a frame outside usable memory"
        );

        let mut next = self.free_head;
        while let Some(current) = next {
            assert_ne!(current, frame, "frame freed more than once");
            next = self.read_free_next(current);
        }

        let next_addr = self
            .free_head
            .map_or(0, |head| head.start_address().as_u64());
        unsafe {
            self.frame_ptr(frame)
                .cast::<u64>()
                .write_unaligned(next_addr);
        }
        self.free_head = Some(frame);
    }

    fn frame_ptr(&self, frame: PhysFrame<Size4KiB>) -> *mut u8 {
        (self.offset + frame.start_address().as_u64()).as_mut_ptr()
    }

    fn read_free_next(&self, frame: PhysFrame<Size4KiB>) -> Option<PhysFrame<Size4KiB>> {
        let next = unsafe { self.frame_ptr(frame).cast::<u64>().read_unaligned() };
        (next != 0).then(|| PhysFrame::containing_address(PhysAddr::new(next)))
    }

    #[cfg(test)]
    fn free_frame_count(&self) -> usize {
        let mut count = 0;
        let mut next = self.free_head;
        while let Some(frame) = next {
            count += 1;
            next = self.read_free_next(frame);
        }
        count
    }
}

unsafe impl FrameAllocator<Size4KiB> for BootInfoFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        const FRAME_SIZE: u64 = Size4KiB::SIZE;

        if let Some(frame) = self.free_head {
            self.free_head = self.read_free_next(frame);
            return Some(frame);
        }

        while let Some(region) = self.memory_regions.get(self.region) {
            if region.kind == MemoryRegionKind::Usable {
                // Never start below the region, and only hand out frames that are
                // fully contained in it (regions are not guaranteed to be aligned).
                let addr = self.next_addr.max(region.start);
                let frame_start = PhysAddr::new(addr).align_up(FRAME_SIZE).as_u64();

                // Skip the null frame: a physical address of 0 is too easy to
                // confuse with a null pointer.
                let frame_start = frame_start.max(FRAME_SIZE);

                if frame_start + FRAME_SIZE <= region.end {
                    self.next_addr = frame_start + FRAME_SIZE;
                    return Some(PhysFrame::containing_address(PhysAddr::new(frame_start)));
                }
            }

            // Current region is exhausted (or not usable): move to the next one.
            self.region += 1;
        }

        None
    }
}

pub struct Memory {
    pub frames: BootInfoFrameAllocator,
    pub offset: VirtAddr,
    pub kernel_pml4: PhysFrame,
}

static MEMORY: spin::Mutex<Option<Memory>> = spin::Mutex::new(None);

static KERNEL_PML4: spin::Once<PhysFrame> = spin::Once::new();

pub fn init_memory(mem: Memory) {
    KERNEL_PML4.call_once(|| mem.kernel_pml4);
    *MEMORY.lock() = Some(mem);
}

/// The page tables kernel-only tasks run in.
pub fn kernel_pml4() -> PhysFrame {
    *KERNEL_PML4.get().expect("memory not initialized")
}

pub fn with<R>(f: impl FnOnce(&mut Memory) -> R) -> R {
    without_interrupts(|| f(MEMORY.lock().as_mut().expect("memory not initialized")))
}

impl Memory {
    pub fn phys_to_virt(&self, frame: PhysFrame<Size4KiB>) -> VirtAddr {
        self.offset + frame.start_address().as_u64()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(4096))]
    struct TestMemory([u8; 2 * Size4KiB::SIZE as usize]);

    static TEST_REGIONS: [MemoryRegion; 1] = [MemoryRegion {
        start: Size4KiB::SIZE,
        end: 3 * Size4KiB::SIZE,
        kind: MemoryRegionKind::Usable,
    }];
    static mut TEST_MEMORY: TestMemory = TestMemory([0; 2 * Size4KiB::SIZE as usize]);

    #[test]
    fn deallocated_frames_are_reused() {
        let memory_ptr = unsafe { core::ptr::addr_of_mut!(TEST_MEMORY.0).cast::<u8>() };
        let offset = VirtAddr::new(memory_ptr as u64 - Size4KiB::SIZE);
        let mut allocator = BootInfoFrameAllocator {
            memory_regions: &TEST_REGIONS,
            region: 0,
            next_addr: 0,
            free_head: None,
            offset,
        };

        let first = allocator.allocate_frame().unwrap();
        let second = allocator.allocate_frame().unwrap();
        assert_ne!(first, second);

        unsafe { allocator.deallocate_frame(first) };

        assert_eq!(allocator.allocate_frame(), Some(first));
        assert_eq!(allocator.allocate_frame(), None);
        for _ in 0..1000 {
            unsafe { allocator.deallocate_frame(first) };
            assert_eq!(allocator.free_frame_count(), 1);
            assert_eq!(allocator.allocate_frame(), Some(first));
            assert_eq!(allocator.free_frame_count(), 0);
        }
    }
}

pub fn map_mmio(paddr: u64, size: usize) {
    if size == 0 {
        return;
    }
    with(|m| {
        let table: &mut PageTable = unsafe { &mut *m.phys_to_virt(m.kernel_pml4).as_mut_ptr() };
        let mut mapper = unsafe { OffsetPageTable::new(table, m.offset) };
        let flags = PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::NO_CACHE
            | PageTableFlags::NO_EXECUTE;

        let first = paddr & !0xFFF;
        let end = paddr + size as u64;
        for phys in (first..end).step_by(4096) {
            let virt = m.offset + phys;
            // Already covered by the bootloader's mapping (possibly a huge page).
            if mapper.translate_addr(virt).is_some() {
                continue;
            }
            let page = Page::<Size4KiB>::containing_address(virt);
            let frame = PhysFrame::containing_address(PhysAddr::new(phys));
            unsafe {
                mapper
                    .map_to(page, frame, flags, &mut m.frames)
                    .expect("failed to map MMIO")
                    .flush();
            }
        }
    })
}
