use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use alloc::sync::Arc;
use spin::{Mutex, RwLock};
use virtio_drivers::{
    Error, Result,
    device::net::{TxBuffer, VirtIONet},
    transport::{DeviceType, pci::PciTransport},
};

use crate::{
    drivers::{
        pci_irq::Line,
        virtio::{KernelHal, VirtioDriver},
    },
    fs::providers::dev::{NetworkInterface, NetworkStats, register_net},
};

const BUFFER_LEN: usize = 2048;
const QUEUE_SIZE: usize = 16;
const ETH_HEADER_LENGTH: usize = 14;
const MIN_MTU: usize = 68;
const MAX_MTU: usize = 1500;

const _: () = assert!(QUEUE_SIZE.is_power_of_two());
const _: () = assert!(QUEUE_SIZE <= u16::MAX as usize);

pub(super) struct NetDriver;

impl VirtioDriver for NetDriver {
    fn name(&self) -> &'static str {
        "virtio-net"
    }

    fn device_type(&self) -> DeviceType {
        DeviceType::Network
    }

    fn uses_interrupts(&self) -> bool {
        true
    }

    fn attach(&self, transport: PciTransport, line: Option<Line>) -> Result<()> {
        let device = VirtIONet::<KernelHal, _, QUEUE_SIZE>::new(transport, BUFFER_LEN)?;

        let mac = device.mac_address();
        kinfo!(
            "virtio-net MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            mac[0],
            mac[1],
            mac[2],
            mac[3],
            mac[4],
            mac[5]
        );

        let interface = Arc::new(VirtIoNetInterface::new(device, line));
        match register_net("eth", interface) {
            Ok(name) => kok!("registered /dev/{}", name),
            Err(err) => kerror!("registering virtio-net failed: {:?}", err),
        }

        Ok(())
    }
}

type Device = VirtIONet<KernelHal, PciTransport, QUEUE_SIZE>;

struct VirtIoNetInterface {
    device: Mutex<Device>,
    line: Option<Line>,
    mac: [u8; 6],
    mtu: AtomicUsize,
    up: AtomicBool,

    stats: RwLock<NetworkStats>,
}

impl VirtIoNetInterface {
    pub fn new(device: Device, line: Option<Line>) -> Self {
        let mac = device.mac_address();

        Self {
            device: Mutex::new(device),
            line,
            mac,
            mtu: AtomicUsize::new(MAX_MTU),
            up: AtomicBool::new(false),
            stats: RwLock::new(NetworkStats::default()),
        }
    }
}

impl NetworkInterface for VirtIoNetInterface {
    fn mac_address(&self) -> [u8; 6] {
        self.mac
    }
    fn mtu(&self) -> usize {
        self.mtu.load(Ordering::Relaxed)
    }

    fn is_up(&self) -> bool {
        self.up.load(Ordering::Relaxed)
    }
    fn link_up(&self) -> bool {
        self.device.lock().link_up().unwrap_or(false)
    }

    fn set_up(&self, up: bool) -> fsp::Result<()> {
        self.up.store(up, Ordering::Relaxed);
        Ok(())
    }
    fn set_mtu(&self, mtu: usize) -> fsp::Result<()> {
        if !(MIN_MTU..=MAX_MTU).contains(&mtu) {
            return Err(fsp::FileSystemError::InvalidArgument);
        }
        self.mtu.store(mtu, Ordering::Relaxed);
        Ok(())
    }

    fn rx_avail(&self) -> usize {
        if !self.is_up() {
            return 0;
        }
        let mut device = self.device.lock();
        let ready = device.can_recv()
            || self.line.as_ref().is_some_and(|line| {
                line.rearm(|| drop(device.ack_interrupt())) && device.can_recv()
            });
        usize::from(ready)
    }

    fn rx_read(&self, buf: &mut [u8]) -> fsp::Result<usize> {
        if !self.is_up() || buf.is_empty() {
            return Ok(0);
        }

        let mut device = self.device.lock();
        let rx = match device.receive() {
            Ok(rx) => rx,
            Err(Error::NotReady) => return Ok(0),
            Err(_) => {
                self.stats.write().rx_errors += 1;
                return Err(fsp::FileSystemError::IoError);
            }
        };

        let packet = rx.packet();
        let len = packet.len().min(buf.len());
        buf[..len].copy_from_slice(&packet[..len]);
        let packet_len = packet.len();

        let recycled = device.recycle_rx_buffer(rx);
        drop(device);

        let mut stats = self.stats.write();
        stats.rx_packets += 1;
        stats.rx_bytes += packet_len as u64;
        if recycled.is_err() {
            stats.rx_errors += 1;
        }

        Ok(len)
    }
    fn tx_write(&self, buf: &[u8]) -> fsp::Result<usize> {
        if !self.is_up() {
            self.stats.write().tx_dropped += 1;
            return Err(fsp::FileSystemError::IoError);
        }
        if buf.len() < ETH_HEADER_LENGTH || buf.len() > self.mtu() + ETH_HEADER_LENGTH {
            self.stats.write().tx_dropped += 1;
            return Err(fsp::FileSystemError::InvalidArgument);
        }

        let result = self.device.lock().send(TxBuffer::from(buf));

        let mut stats = self.stats.write();
        match result {
            Ok(()) => {
                stats.tx_packets += 1;
                stats.tx_bytes += buf.len() as u64;
                Ok(buf.len())
            }
            Err(_) => {
                stats.tx_errors += 1;
                Err(fsp::FileSystemError::IoError)
            }
        }
    }

    fn stats(&self) -> NetworkStats {
        *self.stats.read()
    }
}
