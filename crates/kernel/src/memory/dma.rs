use x86_64::structures::paging::FrameAllocator;

use crate::memory::BootInfoFrameAllocator;

pub const DMA_PAGES: usize = 64;

/// Returns the physical address of DMA_PAGES contiguous frames.
pub fn reserve_dma(frames: &mut BootInfoFrameAllocator) -> u64 {
    let mut start = frames
        .allocate_frame()
        .expect("dma")
        .start_address()
        .as_u64();
    let mut len = 1;
    while len < DMA_PAGES {
        let next = frames
            .allocate_frame()
            .expect("dma")
            .start_address()
            .as_u64();
        if next == start + len as u64 * 4096 {
            len += 1;
        } else {
            (start, len) = (next, 1); // crossed a gap, start over
        }
    }
    start
}
