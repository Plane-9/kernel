use crate::page::alloc_frames;

pub const DMA_PAGES: usize = 64;
const _: () = assert!(DMA_PAGES.is_power_of_two());

/// Returns the physical address of DMA_PAGES contiguous frames.
pub fn reserve_dma() -> u64 {
    alloc_frames(DMA_PAGES.trailing_zeros() as usize)
        .expect("dma")
        .start_address()
        .as_u64()
}
