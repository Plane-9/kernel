use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
    mapper::MapToError,
};

use crate::memory;

pub const USER_SLOT: usize = 1; // 0x0000_0080_0000_0000..0x0000_0100_0000_0000
pub const USER_BASE: u64 = (USER_SLOT as u64) << 39;
pub const USER_END: u64 = USER_BASE + (1 << 39);

pub struct AddressSpace {
    pml4: PhysFrame,
}

impl AddressSpace {
    pub fn new() -> Option<Self> {
        memory::with(|m| {
            let frame = m.frames.allocate_frame()?;
            let table: &mut PageTable = unsafe { &mut *m.phys_to_virt(frame).as_mut_ptr() };
            let kernel: &PageTable = unsafe { &*m.phys_to_virt(m.kernel_pml4).as_ptr() };
            assert!(
                kernel[USER_SLOT].is_unused(),
                "user slot taken by the kernel"
            );
            table.zero();
            for i in 0..512 {
                table[i] = kernel[i].clone();
            }
            Some(Self { pml4: frame })
        })
    }

    pub fn map(&self, page: Page, flags: PageTableFlags) -> Result<(), MapToError<Size4KiB>> {
        memory::with(|m| {
            let frame = m
                .frames
                .allocate_frame()
                .ok_or(MapToError::FrameAllocationFailed)?;
            unsafe { core::ptr::write_bytes(m.phys_to_virt(frame).as_mut_ptr::<u8>(), 0, 4096) };
            let table = unsafe { &mut *m.phys_to_virt(self.pml4).as_mut_ptr() };
            let mut mapper = unsafe { OffsetPageTable::new(table, m.offset) };
            let parent = PageTableFlags::PRESENT
                | PageTableFlags::WRITABLE
                | PageTableFlags::USER_ACCESSIBLE;
            let flags = flags | PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
            unsafe {
                mapper
                    .map_to_with_table_flags(page, frame, flags, parent, &mut m.frames)?
                    .ignore()
            };
            Ok(())
        })
    }

    pub fn pml4(&self) -> PhysFrame {
        self.pml4
    }
}
