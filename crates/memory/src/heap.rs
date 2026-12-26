use core::{
    alloc::{GlobalAlloc, Layout},
    ptr::null_mut,
};

use crate::page::{self, NIL, PAGE_SIZE, Pages, State, link, unlink};

const MIN_SHIFT: u32 = 3;
const MAX_SHIFT: u32 = 11;
const CLASSES: usize = (MAX_SHIFT - MIN_SHIFT + 1) as usize;
const NO_OBJ: u16 = u16::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Slab(usize),
    /// Frame count and alignment order.
    Pages(u64, usize),
}

impl Kind {
    fn of(layout: Layout) -> Kind {
        let size = layout.size().max(layout.align()).max(1 << MIN_SHIFT);
        if size <= 1 << MAX_SHIFT {
            return Kind::Slab((size.next_power_of_two().trailing_zeros() - MIN_SHIFT) as usize);
        }
        let count = (layout.size().max(1) as u64).div_ceil(PAGE_SIZE);
        let align = (layout.align() as u64 / PAGE_SIZE).max(1);
        Kind::Pages(count, align.trailing_zeros() as usize)
    }
}

pub(crate) struct Slabs {
    partial: [u32; CLASSES],
}

impl Slabs {
    pub const fn new() -> Self {
        Self {
            partial: [NIL; CLASSES],
        }
    }

    fn alloc(&mut self, pages: &mut Pages, class: usize) -> Option<*mut u8> {
        let size = 1usize << (class as u32 + MIN_SHIFT);
        let pfn = match self.partial[class] {
            NIL => self.grow(pages, class)?,
            pfn => pfn,
        };
        let base = pages.virt(pfn);
        let m = &mut pages.meta[pfn as usize];
        let obj = unsafe { base.add(m.free as usize * size) };
        m.free = unsafe { obj.cast::<u16>().read() };
        m.inuse += 1;
        if m.free == NO_OBJ {
            unlink(pages.meta, &mut self.partial[class], pfn);
        }
        Some(obj)
    }

    fn grow(&mut self, pages: &mut Pages, class: usize) -> Option<u32> {
        let size = 1usize << (class as u32 + MIN_SHIFT);
        let pfn = pages.alloc(0)?;
        let base = pages.virt(pfn);
        let count = PAGE_SIZE as usize / size;
        for i in 0..count {
            let next = if i + 1 < count { i as u16 + 1 } else { NO_OBJ };
            unsafe { base.add(i * size).cast::<u16>().write(next) };
        }
        let m = &mut pages.meta[pfn as usize];
        m.state = State::Slab;
        m.order = class as u8;
        m.free = 0;
        m.inuse = 0;
        link(pages.meta, &mut self.partial[class], pfn);
        Some(pfn)
    }

    unsafe fn free(&mut self, pages: &mut Pages, ptr: *mut u8, class: usize) {
        let size = 1usize << (class as u32 + MIN_SHIFT);
        let pfn = pages.pfn_of(ptr);
        let m = &mut pages.meta[pfn as usize];
        let offset = ptr as usize % PAGE_SIZE as usize;
        assert!(
            m.state == State::Slab
                && m.order as usize == class
                && m.inuse > 0
                && offset.is_multiple_of(size),
            "bad heap free at {ptr:p}"
        );

        unsafe { ptr.cast::<u16>().write(m.free) };
        let was_full = m.free == NO_OBJ;
        m.free = (offset / size) as u16;
        m.inuse -= 1;
        let empty = m.inuse == 0;
        if was_full {
            link(pages.meta, &mut self.partial[class], pfn);
        }

        let alone = self.partial[class] == pfn && pages.meta[pfn as usize].next == NIL;
        if empty && !alone {
            unlink(pages.meta, &mut self.partial[class], pfn);
            pages.meta[pfn as usize].state = State::Used;
            pages.free(pfn, 0);
        }
    }
}

#[cfg_attr(test, allow(dead_code))]
struct Allocator;

unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let kind = Kind::of(layout);
        let count = match kind {
            Kind::Slab(_) => 1,
            Kind::Pages(count, _) => count,
        };
        page::alloc_or_reclaim(count, |k| match kind {
            Kind::Slab(class) => k.slabs.alloc(&mut k.pages, class),
            Kind::Pages(count, order) => k
                .pages
                .alloc_exact(count, order)
                .map(|pfn| k.pages.virt(pfn)),
        })
        .unwrap_or(null_mut())
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        page::with_kmem(|k| match Kind::of(layout) {
            Kind::Slab(class) => unsafe { k.slabs.free(&mut k.pages, ptr, class) },
            Kind::Pages(count, _) => {
                let pfn = k.pages.pfn_of(ptr);
                k.pages.free_range(pfn, count as u32)
            }
        })
        .expect("heap free before init");
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (Kind::of(layout), Kind::of(new)) {
            (old, new) if old == new => return ptr,
            (Kind::Pages(old, _), Kind::Pages(new, _)) if new < old => {
                page::with_kmem(|k| {
                    let pfn = k.pages.pfn_of(ptr);
                    k.pages.free_range(pfn + new as u32, (old - new) as u32)
                });
                return ptr;
            }
            _ => {}
        }
        let moved = unsafe { self.alloc(new) };
        if !moved.is_null() {
            unsafe {
                moved.copy_from_nonoverlapping(ptr, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        moved
    }
}

#[cfg_attr(not(test), global_allocator)]
#[cfg_attr(test, allow(dead_code))]
static ALLOCATOR: Allocator = Allocator;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::pages;
    use alloc::vec::Vec;

    #[test]
    fn layouts_pick_the_right_kind() {
        let l = |size, align| Kind::of(Layout::from_size_align(size, align).unwrap());
        assert_eq!(l(1, 1), Kind::Slab(0));
        assert_eq!(l(9, 8), Kind::Slab(1));
        assert_eq!(l(8, 64), Kind::Slab(3));
        assert_eq!(l(2048, 8), Kind::Slab(8));
        assert_eq!(l(2049, 8), Kind::Pages(1, 0));
        assert_eq!(l(8, 4096), Kind::Pages(1, 0));
        assert_eq!(l(12289, 8), Kind::Pages(4, 0));
        assert_eq!(l(4096, 16384), Kind::Pages(1, 2));
    }

    #[test]
    fn slabs_hand_out_distinct_objects_and_give_pages_back() {
        let mut p = pages(256);
        let mut s = Slabs::new();
        let mut live = Vec::new();
        for class in 0..CLASSES {
            let size = 1usize << (class as u32 + MIN_SHIFT);
            for i in 0..3 * PAGE_SIZE as usize / size {
                let obj = s.alloc(&mut p, class).unwrap();
                assert_eq!(obj as usize % size, 0);
                unsafe { obj.write_bytes(i as u8, size) };
                live.push((obj, class, i as u8));
            }
        }
        assert_eq!(p.free_count(), 256 - 3 * CLASSES);

        for &(obj, class, fill) in &live {
            let size = 1usize << (class as u32 + MIN_SHIFT);
            let bytes = unsafe { core::slice::from_raw_parts(obj, size) };
            assert!(bytes.iter().all(|&b| b == fill), "object overwritten");
        }
        for (obj, class, _) in live {
            unsafe { s.free(&mut p, obj, class) };
        }
        assert_eq!(p.free_count(), 256 - CLASSES);
    }

    #[test]
    #[should_panic(expected = "bad heap free")]
    fn freeing_into_the_wrong_class_panics() {
        let mut p = pages(8);
        let mut s = Slabs::new();
        let obj = s.alloc(&mut p, 2).unwrap();
        unsafe { s.free(&mut p, obj, 3) };
    }
}
