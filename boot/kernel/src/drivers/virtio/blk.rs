use alloc::{sync::Arc, vec::Vec};
use block::{BlockDevice, Cached};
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

        let disk = VirtioDisk {
            sectors: device.capacity(), // in 512-byte sectors
            read_only: device.readonly(),
            dev: Mutex::new(Raw(device)),
        };
        let disk = Arc::new(Cached::new(disk, cache_size()));
        CACHES.lock().push(disk.clone());
        memory::set_reclaim(shrink_caches);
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

static CACHES: Mutex<Vec<Arc<Cached<VirtioDisk>>>> = Mutex::new(Vec::new());

/// Frees at least `bytes` of the caches if they have that much. Returns how much it freed.
fn shrink_caches(bytes: usize) -> usize {
    // Only locked while a disk is being added.
    let Some(caches) = CACHES.try_lock() else {
        return 0;
    };
    let mut freed = 0;
    for cache in caches.iter() {
        freed += cache.shrink(bytes.saturating_sub(freed));
    }
    freed
}

/// Makes every disk store what was written to it.
pub fn flush_all() -> Result<()> {
    let disks = CACHES.lock().clone();
    disks.iter().try_for_each(|disk| disk.flush())
}

/// Returns how much memory to cache a disk in: a sixteenth of what is free, up to 64 MiB.
fn cache_size() -> usize {
    let (free, _) = memory::stats();
    (free as usize / 16).min(64 << 20)
}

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
