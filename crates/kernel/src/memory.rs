use bootloader_api::info::{MemoryRegion, MemoryRegionKind, MemoryRegions};
use x86_64::{
    PhysAddr, VirtAddr,
    registers::control::Cr3,
    structures::paging::{
        FrameAllocator, OffsetPageTable, PageSize, PageTable, PhysFrame, Size4KiB,
        page_table::FrameError,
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

pub unsafe fn translate_addr(addr: VirtAddr, physical_memory_offset: VirtAddr) -> Option<PhysAddr> {
    translate_addr_inner(addr, physical_memory_offset)
}

fn translate_addr_inner(addr: VirtAddr, physical_memory_offset: VirtAddr)
    -> Option<PhysAddr>
{
    // read the active level 4 frame from the CR3 register
    let (level_4_table_frame, _) = Cr3::read();

    let table_indexes = [
        addr.p4_index(), addr.p3_index(), addr.p2_index(), addr.p1_index()
    ];
    let mut frame = level_4_table_frame;

    // traverse the multi-level page table
    for &index in &table_indexes {
        // convert the frame into a page table reference
        let virt = physical_memory_offset + frame.start_address().as_u64();
        let table_ptr: *const PageTable = virt.as_ptr();
        let table = unsafe {&*table_ptr};

        // read the page table entry and update `frame`
        let entry = &table[index];
        frame = match entry.frame() {
            Ok(frame) => frame,
            Err(FrameError::FrameNotPresent) => return None,
            Err(FrameError::HugeFrame) => panic!("huge pages not supported"),
        };
    }

    // calculate the physical address by adding the page offset
    Some(frame.start_address() + u64::from(addr.page_offset()))
}

/// A `FrameAllocator` that hands out the usable frames reported by the bootloader.
///
/// Frames are returned in ascending physical address order, walking each
/// `Usable` region of the memory map in turn. Frames are never reused, since
/// there is no deallocation support (yet).
pub struct BootInfoFrameAllocator {
    memory_regions: &'static [MemoryRegion],
    /// Index into `memory_regions` of the region currently being consumed.
    region: usize,
    /// Physical address of the next frame to hand out within that region.
    next_addr: u64,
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
    pub unsafe fn init(memory_regions: &'static MemoryRegions) -> Self {
        BootInfoFrameAllocator {
            memory_regions,
            region: 0,
            next_addr: 0,
        }
    }
}

unsafe impl FrameAllocator<Size4KiB> for BootInfoFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        const FRAME_SIZE: u64 = Size4KiB::SIZE;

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
