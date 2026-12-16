use alloc::{string::String, sync::Arc, vec, vec::Vec};
use block::BlockDevice;
use core::ptr::NonNull;
use ext4::{Ext4, ROOT_INODE};
use fsp::{FileSystemError, Result};
use spin::Mutex;
use virtio_drivers::{
    BufferDirection, Hal, PhysAddr,
    device::blk::VirtIOBlk,
    transport::{
        DeviceType,
        pci::{
            PciTransport,
            bus::{Command, ConfigurationAccess, DeviceFunction, PciRoot},
            virtio_device_type,
        },
    },
};

use super::pci::PciDevice;
use crate::fs::providers::dev::register_disk;
use memory::{self, DMA_PAGES};

/// (physical base, bitmap of used pages).
pub static POOL: Mutex<(u64, u64)> = Mutex::new((0, 0));

pub fn init_dma_pool(base: u64) {
    *POOL.lock() = (base, 0);
}

fn virt(paddr: u64) -> NonNull<u8> {
    let addr = memory::with(|m| m.offset + paddr);
    NonNull::new(addr.as_mut_ptr()).unwrap()
}

pub struct KernelHal;

unsafe impl Hal for KernelHal {
    fn dma_alloc(pages: usize, _: BufferDirection) -> (PhysAddr, NonNull<u8>) {
        assert!(pages > 0 && pages < DMA_PAGES);
        let paddr = {
            let mut pool = POOL.lock();
            let mask = (1u64 << pages) - 1;
            let i = (0..=DMA_PAGES - pages)
                .find(|&i| pool.1 & (mask << i) == 0)
                .expect("DMA pool full");
            pool.1 |= mask << i;
            pool.0 + i as u64 * 4096
        };
        unsafe { virt(paddr).as_ptr().write_bytes(0, pages * 4096) };
        (paddr as PhysAddr, virt(paddr))
    }

    unsafe fn dma_dealloc(paddr: PhysAddr, _: NonNull<u8>, pages: usize) -> i32 {
        let mut pool = POOL.lock();
        let i = (paddr as u64 - pool.0) / 4096;
        pool.1 &= !(((1u64 << pages) - 1) << i);
        0
    }

    unsafe fn mmio_phys_to_virt(paddr: PhysAddr, size: usize) -> NonNull<u8> {
        memory::map_mmio(paddr as u64, size);
        virt(paddr as u64)
    }

    // Heap buffers may not be contiguous, so copy through the pool.
    unsafe fn share(buffer: NonNull<[u8]>, dir: BufferDirection) -> PhysAddr {
        let (paddr, v) = Self::dma_alloc(buffer.len().div_ceil(4096), dir);
        if dir != BufferDirection::DeviceToDriver {
            unsafe {
                v.as_ptr()
                    .copy_from(buffer.as_ptr() as *const u8, buffer.len());
            }
        }
        paddr
    }

    unsafe fn unshare(paddr: PhysAddr, buffer: NonNull<[u8]>, dir: BufferDirection) {
        let v = virt(paddr as u64);
        unsafe {
            if dir != BufferDirection::DriverToDevice {
                v.as_ptr().copy_to(buffer.as_ptr() as *mut u8, buffer.len());
            }
            Self::dma_dealloc(paddr, v, buffer.len().div_ceil(4096));
        }
    }
}

struct PortCam;

fn pci(f: DeviceFunction) -> PciDevice {
    PciDevice {
        bus: f.bus,
        slot: f.device,
        func: f.function,
        vendor: 0,
        device: 0,
    }
}

impl ConfigurationAccess for PortCam {
    fn read_word(&self, f: DeviceFunction, offset: u8) -> u32 {
        pci(f).read(offset)
    }
    fn write_word(&mut self, f: DeviceFunction, offset: u8, data: u32) {
        pci(f).write(offset, data)
    }
    unsafe fn unsafe_clone(&self) -> Self {
        PortCam
    }
}

const SECTOR: usize = 512;
/// Sectors per request. Every buffer is copied through the DMA pool, so a big
/// request would overflow it.
const MAX_SECTORS: usize = 32; // 16 KiB or 4 pages

struct Raw(VirtIOBlk<KernelHal, PciTransport>);
unsafe impl Send for Raw {} // only used behind the Mutex below

pub struct VirtioDisk {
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
}

fn init(root: &mut PciRoot<PortCam>, function: DeviceFunction) -> Option<VirtioDisk> {
    kinfo!("virtio-blk found at {:?}", function);

    root.set_command(function, Command::MEMORY_SPACE | Command::BUS_MASTER);

    let transport = match PciTransport::new::<KernelHal, _>(root, function) {
        Ok(transport) => transport,
        Err(e) => {
            kerror!("PciTransport creation failed: {:?}", e);
            return None;
        }
    };

    match VirtIOBlk::new(transport) {
        Ok(device) => {
            kok!("virtio-blk initialized");
            Some(VirtioDisk {
                sectors: device.capacity(), // in 512-byte sectors
                read_only: device.readonly(),
                dev: Mutex::new(Raw(device)),
            })
        }
        Err(e) => {
            kerror!("VirtIOBlk initialization failed: {:?}", e);
            None
        }
    }
}

/// Returns every virtio-blk device on PCI bus 0.
pub fn probe_all() -> Vec<VirtioDisk> {
    let mut root = PciRoot::new(PortCam);

    let functions: Vec<DeviceFunction> = root
        .enumerate_bus(0)
        .filter(|(_, info)| virtio_device_type(info) == Some(DeviceType::Block))
        .map(|(function, _)| function)
        .collect();

    functions
        .into_iter()
        .filter_map(|function| init(&mut root, function))
        .collect()
}

/// Finds the disks and exposes them as `/dev/blk0`, `/dev/blk0p1`, `/dev/blk1`, ...
pub fn register_all() {
    for disk in probe_all() {
        let disk = Arc::new(disk);

        match Ext4::mount(disk.clone()) {
            Ok(fs) => {
                kok!("virtio-blk mounted as ext4");
                kinfo!("ext4 superblock: {:?}", fs.superblock());
                let root = fs.read_inode(ROOT_INODE).expect("root inode");
                kok!(
                    "ext4 mounted, root is {:?}, mode {:o}",
                    root.kind(),
                    root.mode
                );

                let mut buf = vec![0u8; 10];
                match fs
                    .read_inode(13)
                    .map(|inode| fs.read_at(&inode, 0, &mut buf))
                {
                    Ok(_) => kinfo!("Read data: {:?}", String::from_utf8_lossy(&buf)),
                    Err(e) => kerror!("Failed to read data: {:?}", e),
                }
            }
            Err(e) => kerror!("virtio-blk mount failed: {:?}", e),
        }

        match register_disk("blk", disk) {
            Ok(name) => kok!("registered /dev/{}", name),
            Err(e) => kerror!("registering virtio-blk failed: {:?}", e),
        }
    }
}
