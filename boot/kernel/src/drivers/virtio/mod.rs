//! VirtIO device drivers.

pub mod blk;
mod net;

use alloc::vec::Vec;
use core::ptr::NonNull;
use spin::Mutex;
use virtio_drivers::{
    BufferDirection, Hal, PhysAddr,
    transport::{
        DeviceType,
        pci::{
            PciTransport,
            bus::{Command, ConfigurationAccess, DeviceFunction, PciRoot},
            virtio_device_type,
        },
    },
};

use super::{pci::PciDevice, pci_irq::Line};
use memory::{self, DMA_PAGES};

/// Interface between PCI enumeration and a virtio device driver.
trait VirtioDriver: Sync {
    /// Name used in log messages.
    fn name(&self) -> &'static str;

    /// The kind of virtio device this driver handles.
    fn device_type(&self) -> DeviceType;

    /// Returns whether the driver handles interrupts.
    fn uses_interrupts(&self) -> bool {
        false
    }

    /// Takes ownership of the device. `line` is `None` if it raises no interrupts.
    fn attach(&self, transport: PciTransport, line: Option<Line>) -> virtio_drivers::Result<()>;
}

// !! VirtIO Drivers !!
// New VirtIO Drivers must be included in the `DRIVERS` array below.
// The driver must implement the `VirtioDriver` trait above so registration
// can be done automatically during PCI enumeration.
static DRIVERS: &[&dyn VirtioDriver] = &[&blk::BlkDriver, &net::NetDriver];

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
    fn dma_alloc(
        pages: usize,
        _: BufferDirection,
        _access_platform: bool,
    ) -> (PhysAddr, NonNull<u8>) {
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

    unsafe fn dma_dealloc(
        paddr: PhysAddr,
        _: NonNull<u8>,
        pages: usize,
        _access_platform: bool,
    ) -> i32 {
        let mut pool = POOL.lock();
        let i = (paddr as u64 - pool.0) / 4096;
        pool.1 &= !(((1u64 << pages) - 1) << i);
        0
    }

    unsafe fn mmio_phys_to_virt(paddr: PhysAddr, size: usize) -> NonNull<u8> {
        memory::map_mmio(paddr as u64, size);
        virt(paddr as u64)
    }

    unsafe fn share(
        buffer: NonNull<[u8]>,
        dir: BufferDirection,
        access_platform: bool,
    ) -> PhysAddr {
        let (paddr, v) = Self::dma_alloc(buffer.len().div_ceil(4096), dir, access_platform);
        if dir != BufferDirection::DeviceToDriver {
            unsafe {
                v.as_ptr()
                    .copy_from(buffer.as_ptr() as *const u8, buffer.len());
            }
        }
        paddr
    }

    unsafe fn unshare(
        paddr: PhysAddr,
        buffer: NonNull<[u8]>,
        dir: BufferDirection,
        access_platform: bool,
    ) {
        let v = virt(paddr as u64);
        unsafe {
            if dir != BufferDirection::DriverToDevice {
                v.as_ptr().copy_to(buffer.as_ptr() as *mut u8, buffer.len());
            }
            Self::dma_dealloc(paddr, v, buffer.len().div_ceil(4096), access_platform);
        }
    }
}

/// Offset in the PCI configuration space.
const INTERRUPT_LINE: u8 = 0x3C;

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

/// Enables the PCI function, builds its transport and hands it to the driver.
fn attach(root: &mut PciRoot<PortCam>, function: DeviceFunction, driver: &dyn VirtioDriver) {
    let name = driver.name();
    kinfo!("{} found at {:?}", name, function);

    let line = pci(function).read(INTERRUPT_LINE) as u8;
    let line = Line::new(line).filter(|_| driver.uses_interrupts());
    let mut command = Command::MEMORY_SPACE | Command::BUS_MASTER;
    // An interrupt nobody acknowledges would block a shared line.
    command.set(Command::INTERRUPT_DISABLE, line.is_none());
    root.set_command(function, command);

    // SAFETY: this is the only driver for `device_function`, and nothing else
    // accesses the device while the transport exists.
    let transport = unsafe { PciTransport::new::<KernelHal, _>(root, function) };
    let transport = match transport {
        Ok(transport) => transport,
        Err(e) => {
            kerror!("{}: PciTransport creation failed: {:?}", name, e);
            return;
        }
    };

    if let Err(e) = driver.attach(transport, line) {
        kerror!("{}: initialization failed: {:?}", name, e);
    }
}

/// Attaches a driver to every supported virtio device on PCI bus 0.
pub fn register_all() {
    let mut root = PciRoot::new(PortCam);

    let found: Vec<(DeviceFunction, &dyn VirtioDriver)> = root
        .enumerate_bus(0)
        .filter_map(|(function, info)| {
            let kind = virtio_device_type(&info)?;
            let driver = DRIVERS.iter().find(|d| d.device_type() == kind)?;
            Some((function, *driver))
        })
        .collect();

    for (function, driver) in found {
        attach(&mut root, function, driver);
    }
}
