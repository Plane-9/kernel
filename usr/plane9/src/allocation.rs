use crate::sync::Mutex;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{NonNull, null_mut};
use linked_list_allocator::Heap;

pub struct Allocator(Mutex<Heap>);

const CHUNK: usize = 64 * 1024;

unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut heap = self.0.lock();
        if let Ok(p) = heap.allocate_first_fit(layout) {
            return p.as_ptr();
        }
        // Out of space: grow by enough for this request, at least CHUNK.
        let need = (layout.size() + layout.align() + 64 + 4095) & !4095;
        let grow = need.max(CHUNK);
        let base = match crate::sys::sbrk(grow as u64) {
            Ok(b) => b,
            Err(e) => crate::sys::exit(100 + e.0 as i32), // 112 = ENOMEM, 38 = ENOSYS
        };
        unsafe {
            if heap.size() == 0 {
                heap.init(base as usize, grow);
            } else {
                heap.extend(grow); // contiguous, since brk only grows upward
            }
        }
        heap.allocate_first_fit(layout)
            .map_or(null_mut(), |p| p.as_ptr())
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe {
            self.0
                .lock()
                .deallocate(NonNull::new_unchecked(ptr), layout)
        };
    }
}

#[global_allocator]
static ALLOC: Allocator = Allocator(Mutex::new(Heap::empty()));
