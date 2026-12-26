//! Plane 9 Memory Management
//!
//! This crate defines the memory management system for Plane 9.

#![no_std]
extern crate alloc;

mod dma;
pub mod heap;
pub mod page;
pub mod space;

pub use dma::{DMA_PAGES, reserve_dma};
pub use page::{Frames, alloc_frames, free_frames, init as init_pages, set_reclaim, stats};

use x86_64::{
    PhysAddr, VirtAddr,
    instructions::interrupts::without_interrupts,
    structures::paging::{
        Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB, Translate,
    },
};

pub struct Memory {
    pub frames: Frames,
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
