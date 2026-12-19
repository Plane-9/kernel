use alloc::vec::Vec;
use spin::Mutex;
use x86_64::{
    VirtAddr,
    structures::paging::{
        FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame,
        Size4KiB, Translate,
        mapper::{MapToError, TranslateResult},
    },
};

use crate::with;

pub const USER_SLOT: usize = 1; // 0x0000_0080_0000_0000..0x0000_0100_0000_0000
pub const USER_BASE: u64 = (USER_SLOT as u64) << 39;
pub const USER_END: u64 = USER_BASE + (1 << 39);
#[derive(Clone, Copy)]
struct Heap {
    start: u64,
    brk: u64,
    mapped_end: u64,
    limit: u64,
}

pub struct AddressSpace {
    pml4: PhysFrame,
    heap: Mutex<Heap>,
}

impl AddressSpace {
    pub fn new() -> Option<Self> {
        with(|m| {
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
            Some(Self {
                pml4: frame,
                heap: Mutex::new(Heap {
                    start: 0,
                    brk: 0,
                    mapped_end: 0,
                    limit: 0,
                }),
            })
        })
    }

    pub fn map(&self, page: Page, flags: PageTableFlags) -> Result<(), MapToError<Size4KiB>> {
        with(|m| {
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
            match unsafe {
                mapper.map_to_with_table_flags(page, frame, flags, parent, &mut m.frames)
            } {
                Ok(flush) => {
                    flush.ignore();
                    Ok(())
                }
                Err(error) => {
                    unsafe { m.frames.deallocate_frame(frame) };
                    Err(error)
                }
            }
        })
    }

    pub fn write_to_user(&self, start: u64, bytes: &[u8]) -> bool {
        self.copy_bytes(start, bytes, true)
    }

    /// Populate a new address space before it is scheduled; unlike syscall
    /// writes, ELF loading is allowed to initialize read-only pages.
    pub fn load_bytes(&self, start: u64, bytes: &[u8]) -> bool {
        self.copy_bytes(start, bytes, false)
    }

    fn copy_bytes(&self, start: u64, bytes: &[u8], require_writable: bool) -> bool {
        self.with_user_range(
            start,
            bytes.len(),
            require_writable,
            |done, page, count| unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr().add(done), page, count)
            },
        )
    }

    /// Copies user memory into `out`; the range cannot be unmapped halfway through.
    pub fn read_from_user(&self, start: u64, out: &mut [u8]) -> bool {
        self.with_user_range(start, out.len(), false, |done, page, count| unsafe {
            core::ptr::copy_nonoverlapping(page, out.as_mut_ptr().add(done), count)
        })
    }

    /// Calls `f(done, page, count)` for each piece of [start, start+len) once all of it is
    /// checked mapped, holding the memory lock throughout.
    fn with_user_range(
        &self,
        start: u64,
        len: usize,
        require_writable: bool,
        mut f: impl FnMut(usize, *mut u8, usize),
    ) -> bool {
        if len == 0 {
            return true;
        }
        let Ok(len64) = u64::try_from(len) else {
            return false;
        };
        let Some(end) = start.checked_add(len64) else {
            return false;
        };
        if start < USER_BASE || end > USER_END {
            return false;
        }

        with(|m| {
            let table = unsafe { &mut *m.phys_to_virt(self.pml4).as_mut_ptr() };
            let mapper = unsafe { OffsetPageTable::new(table, m.offset) };
            let first = Page::<Size4KiB>::containing_address(VirtAddr::new(start));
            let last = Page::<Size4KiB>::containing_address(VirtAddr::new(end - 1));
            if !Page::range_inclusive(first, last).all(|page| {
                match mapper.translate(page.start_address()) {
                    TranslateResult::Mapped { flags, .. } => {
                        flags.contains(PageTableFlags::USER_ACCESSIBLE)
                            && (!require_writable || flags.contains(PageTableFlags::WRITABLE))
                    }
                    _ => false,
                }
            }) {
                return false;
            }

            let mut done = 0;
            while done < len {
                let address = start + done as u64;
                let TranslateResult::Mapped { frame, offset, .. } =
                    mapper.translate(VirtAddr::new(address))
                else {
                    return false;
                };
                let page_remaining = (4096 - (address & 4095)) as usize;
                let count = page_remaining.min(len - done);
                let page = m.offset + frame.start_address().as_u64() + offset;
                f(done, page.as_mut_ptr(), count);
                done += count;
            }
            true
        })
    }

    pub fn pml4(&self) -> PhysFrame {
        self.pml4
    }

    pub fn is_user_range_ok(&self, start: u64, len: u64, write: bool) -> bool {
        if len == 0 {
            return true;
        }
        let Some(end) = start.checked_add(len) else {
            return false;
        };
        if start < USER_BASE || end > USER_END {
            return false;
        }

        with(|m| {
            let table = unsafe { &mut *m.phys_to_virt(self.pml4).as_mut_ptr() };
            let mapper = unsafe { OffsetPageTable::new(table, m.offset) };
            let first = Page::<Size4KiB>::containing_address(VirtAddr::new(start));
            let last = Page::<Size4KiB>::containing_address(VirtAddr::new(start + len - 1));
            Page::range_inclusive(first, last).all(|p| match mapper.translate(p.start_address()) {
                TranslateResult::Mapped { flags, .. } => {
                    flags.contains(PageTableFlags::USER_ACCESSIBLE)
                        && (!write || flags.contains(PageTableFlags::WRITABLE))
                }
                _ => false,
            })
        })
    }

    pub fn set_heap(&self, start: u64, limit: u64) {
        *self.heap.lock() = Heap {
            start,
            brk: start,
            mapped_end: start,
            limit,
        };
    }

    pub fn brk(&self, new: u64) -> Option<u64> {
        let mut h = self.heap.lock();
        if new == 0 {
            return Some(h.brk);
        }
        if new < h.start || new > h.limit {
            return None;
        }
        let want = new.checked_add(4095)? & !4095;
        while h.mapped_end < want {
            let page = Page::containing_address(VirtAddr::new(h.mapped_end));
            self.map(page, PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE)
                .ok()?;
            h.mapped_end += 4096;
        }
        h.brk = new;
        Some(new)
    }

    fn user_pages(&self) -> Option<Vec<(u64, PhysFrame, PageTableFlags)>> {
        with(|m| {
            let offset = m.offset;
            let table = |f: PhysFrame| -> &'static PageTable {
                unsafe { &*(offset + f.start_address().as_u64()).as_ptr() }
            };
            let mut pages = Vec::new();
            let root = &table(self.pml4)[USER_SLOT];
            if root.is_unused() {
                return Some(pages);
            }
            let pdpt = table(PhysFrame::containing_address(root.addr()));
            for (i, e) in pdpt.iter().enumerate().filter(|(_, e)| !e.is_unused()) {
                let pd = table(PhysFrame::containing_address(e.addr()));
                for (j, e) in pd.iter().enumerate().filter(|(_, e)| !e.is_unused()) {
                    let pt = table(PhysFrame::containing_address(e.addr()));
                    for (k, e) in pt.iter().enumerate().filter(|(_, e)| !e.is_unused()) {
                        let addr = USER_BASE
                            + ((i as u64) << 30)
                            + ((j as u64) << 21)
                            + ((k as u64) << 12);
                        let frame = PhysFrame::containing_address(e.addr());
                        pages.try_reserve(1).ok()?;
                        pages.push((addr, frame, e.flags()));
                    }
                }
            }
            Some(pages)
        })
    }

    /// Deep copy. On failure, dropping `child` frees what was allocated.
    pub fn try_clone(&self) -> Option<Self> {
        let pages = self.user_pages()?;
        let child = Self::new()?;
        for (addr, frame, flags) in pages {
            let keep = flags & (PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE);
            child
                .map(Page::containing_address(VirtAddr::new(addr)), keep)
                .ok()?;
            let src = with(|m| m.phys_to_virt(frame));
            let bytes = unsafe { core::slice::from_raw_parts(src.as_ptr::<u8>(), 4096) };
            if !child.load_bytes(addr, bytes) {
                return None;
            }
        }
        *child.heap.lock() = *self.heap.lock();
        Some(child)
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        assert_ne!(
            x86_64::registers::control::Cr3::read().0,
            self.pml4,
            "cannot drop the address space loaded in CR3"
        );

        with(|m| {
            let pml4: &PageTable = unsafe { &*m.phys_to_virt(self.pml4).as_ptr() };
            let user_slot = &pml4[USER_SLOT];
            if !user_slot.is_unused() {
                assert!(
                    !user_slot.flags().contains(PageTableFlags::HUGE_PAGE),
                    "huge page in user PML4 slot"
                );
                let pdpt_frame = user_slot.frame().expect("invalid user PML4 entry");
                let pdpt: &PageTable = unsafe { &*m.phys_to_virt(pdpt_frame).as_ptr() };

                for pdpt_entry in pdpt.iter() {
                    if pdpt_entry.is_unused() {
                        continue;
                    }
                    assert!(
                        !pdpt_entry.flags().contains(PageTableFlags::HUGE_PAGE),
                        "huge page in user PDPT"
                    );
                    let pd_frame = pdpt_entry.frame().expect("invalid user PDPT entry");
                    let pd: &PageTable = unsafe { &*m.phys_to_virt(pd_frame).as_ptr() };

                    for pd_entry in pd.iter() {
                        if pd_entry.is_unused() {
                            continue;
                        }
                        assert!(
                            !pd_entry.flags().contains(PageTableFlags::HUGE_PAGE),
                            "huge page in user PD"
                        );
                        let pt_frame = pd_entry.frame().expect("invalid user PD entry");
                        let pt: &PageTable = unsafe { &*m.phys_to_virt(pt_frame).as_ptr() };

                        for page_entry in pt.iter() {
                            if !page_entry.is_unused() {
                                assert!(
                                    page_entry.flags().contains(PageTableFlags::PRESENT),
                                    "non-present user page entry"
                                );
                                let frame = PhysFrame::containing_address(page_entry.addr());
                                unsafe { m.frames.deallocate_frame(frame) };
                            }
                        }
                        unsafe { m.frames.deallocate_frame(pt_frame) };
                    }
                    unsafe { m.frames.deallocate_frame(pd_frame) };
                }
                unsafe { m.frames.deallocate_frame(pdpt_frame) };
            }

            unsafe { m.frames.deallocate_frame(self.pml4) };
        });
    }
}

