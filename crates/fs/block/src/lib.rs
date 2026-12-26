#![no_std]
extern crate alloc;

mod cache;
mod partition;

pub use cache::Cached;
pub use partition::{Partition, read_mbr};

use fsp::Result;

pub trait BlockDevice: Send + Sync {
    fn block_size(&self) -> usize;
    fn block_count(&self) -> u64;
    fn read_blocks(&self, first: u64, buf: &mut [u8]) -> Result<()>;
    fn write_blocks(&self, first: u64, buf: &[u8]) -> Result<()>;
    fn read_only(&self) -> bool {
        false
    }

    fn flush(&self) -> Result<()>;
}
