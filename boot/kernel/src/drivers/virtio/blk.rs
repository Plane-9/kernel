use alloc::sync::Arc;
use block::BlockDevice;
use fsp::{FileSystemError, Result};
use spin::Mutex;
use virtio_drivers::{
    device::blk::VirtIOBlk,
    transport::{DeviceType, pci::PciTransport},
};

use super::{KernelHal, VirtioDriver};
use crate::drivers::pci_irq::Line;
use crate::fs::providers::dev::register_disk;

pub(super) struct BlkDriver;

impl VirtioDriver for BlkDriver {
    fn name(&self) -> &'static str {
        "virtio-blk"
    }

    fn device_type(&self) -> DeviceType {
        DeviceType::Block
    }

    fn attach(&self, transport: PciTransport, _: Option<Line>) -> virtio_drivers::Result<()> {
        let device = VirtIOBlk::<KernelHal, _>::new(transport)?;
        kok!("virtio-blk initialized");

        let disk = Arc::new(VirtioDisk {
            sectors: device.capacity(), // in 512-byte sectors
            read_only: device.readonly(),
            dev: Mutex::new(Raw(device)),
        });
        match register_disk("blk", disk) {
            Ok(name) => kok!("registered /dev/{}", name),
            Err(e) => kerror!("registering virtio-blk failed: {:?}", e),
        }
        Ok(())
    }
}

const SECTOR: usize = 512;
/// Sectors per request. Every buffer is copied through the DMA pool, so a big
/// request would overflow it.
const MAX_SECTORS: usize = 32; // 16 KiB or 4 pages

struct Raw(VirtIOBlk<KernelHal, PciTransport>);
/// Safety: It's only used behind a Mutex below.
unsafe impl Send for Raw {}

struct VirtioDisk {
    dev: Mutex<Raw>,
    sectors: u64,
    read_only: bool,
}

fn io_error(e: virtio_drivers::Error) -> FileSystemError {
    kerror!("virtio-blk: {:?}", e);
    FileSystemError::IoError
}

impl VirtioDisk {
    /// Checks that the request is whole sectors and inside the disk.
    fn check(&self, first: u64, len: usize) -> Result<()> {
        let count = (len / SECTOR) as u64;
        if len % SECTOR != 0
            || first
                .checked_add(count)
                .is_none_or(|end| end > self.sectors)
        {
            return Err(FileSystemError::InvalidArgument);
        }
        Ok(())
    }
}

impl BlockDevice for VirtioDisk {
    fn block_size(&self) -> usize {
        SECTOR
    }

    fn block_count(&self) -> u64 {
        self.sectors
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn read_blocks(&self, first: u64, buf: &mut [u8]) -> Result<()> {
        self.check(first, buf.len())?;
        let mut dev = self.dev.lock();
        for (i, chunk) in buf.chunks_mut(MAX_SECTORS * SECTOR).enumerate() {
            let block = first + (i * MAX_SECTORS) as u64;
            dev.0.read_blocks(block as usize, chunk).map_err(io_error)?;
        }
        Ok(())
    }

    fn write_blocks(&self, first: u64, buf: &[u8]) -> Result<()> {
        if self.read_only {
            return Err(FileSystemError::PermissionDenied);
        }
        self.check(first, buf.len())?;
        let mut dev = self.dev.lock();
        for (i, chunk) in buf.chunks(MAX_SECTORS * SECTOR).enumerate() {
            let block = first + (i * MAX_SECTORS) as u64;
            dev.0
                .write_blocks(block as usize, chunk)
                .map_err(io_error)?;
        }
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        self.dev.lock().0.flush().map_err(io_error)
    }
}
