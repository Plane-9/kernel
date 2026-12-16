use alloc::{sync::Arc, vec, vec::Vec};

use crate::BlockDevice;
use fsp::{FileSystemError, Result};

pub struct Partition {
    disk: Arc<dyn BlockDevice>,
    start: u64,
    blocks: u64,
}

impl Partition {
    fn translate(&self, first: u64, len: usize) -> Result<u64> {
        let count = (len / self.disk.block_size()) as u64;
        match first.checked_add(count) {
            Some(end) if end <= self.blocks => Ok(self.start + first),
            _ => Err(FileSystemError::OutOfBounds),
        }
    }
}

impl BlockDevice for Partition {
    fn block_size(&self) -> usize {
        self.disk.block_size()
    }
    fn block_count(&self) -> u64 {
        self.blocks
    }
    fn read_blocks(&self, first: u64, buf: &mut [u8]) -> Result<()> {
        self.disk
            .read_blocks(self.translate(first, buf.len())?, buf)
    }
    fn write_blocks(&self, first: u64, buf: &[u8]) -> Result<()> {
        self.disk
            .write_blocks(self.translate(first, buf.len())?, buf)
    }
    fn read_only(&self) -> bool {
        self.disk.read_only()
    }

    fn flush(&self) -> Result<()> {
        self.disk.flush()
    }
}

pub fn read_mbr(disk: &Arc<dyn BlockDevice>) -> Result<Vec<(u32, Partition)>> {
    let mut found = Vec::new();
    if disk.block_count() == 0 {
        return Ok(found);
    }

    let mut sectors = vec![0; disk.block_size()];
    disk.read_blocks(0, &mut sectors)?;

    let table = &sectors[446..510];
    // Checking the status bytes avoids reading a bare FAT boot sector as a table.
    if sectors[510..512] != [0x55, 0xAA] || table.chunks(16).any(|e| e[0] & 0x7F != 0) {
        return Ok(found);
    }

    for (number, entry) in (1..).zip(table.chunks(16)) {
        let kind = entry[4];
        let start = u64::from(u32::from_le_bytes([
            entry[8], entry[9], entry[10], entry[11],
        ]));
        let blocks = u64::from(u32::from_le_bytes([
            entry[12], entry[13], entry[14], entry[15],
        ]));
        let skipped = matches!(kind, 0 | 0x05 | 0x0F | 0x85 | 0xEE);

        if !skipped && start > 0 && blocks > 0 && start + blocks <= disk.block_count() {
            let disk = disk.clone();
            found.push((
                number,
                Partition {
                    disk,
                    start,
                    blocks,
                },
            ));
        }
    }

    Ok(found)
}
