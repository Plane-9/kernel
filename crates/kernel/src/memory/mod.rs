pub mod heap;
pub mod space;

use bootloader_api::info::{MemoryRegion, MemoryRegionKind, MemoryRegions};
use x86_64::{
    PhysAddr, VirtAddr,
    instructions::interrupts::without_interrupts,
    registers::control::Cr3,
    structures::paging::{
        FrameAllocator, OffsetPageTable, PageSize, PageTable, PhysFrame, Size4KiB,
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
