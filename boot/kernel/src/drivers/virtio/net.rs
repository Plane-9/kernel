use virtio_drivers::{
    Result,
    device::net::VirtIONet,
    transport::{DeviceType, pci::PciTransport},
};

use crate::drivers::virtio::{KernelHal, VirtioDriver};

const BUFFER_LEN: usize = 2048;
const QUEUE_SIZE: usize = 16;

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

    fn attach(&self, transport: PciTransport) -> Result<()> {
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

        Ok(())
    }
}
