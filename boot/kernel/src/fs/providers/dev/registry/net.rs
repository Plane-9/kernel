use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::time::Duration;
use fsp::{FileSystemError, POLL_IN, POLL_OUT, Result};
use spin::RwLock;

use crate::fs::{
    poll,
    providers::dev::{
        Device,
        prot::{Control, ControlRequest, DataCtrlProtocol},
        scheme::DeviceIndexingScheme,
    },
};

/// Polling interval for a NIC without an interrupt line.
const RX_POLL: Duration = Duration::from_millis(1);

#[derive(Debug, Clone, Copy, Default)]
pub struct NetworkStats {
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
}

pub trait NetworkInterface: Send + Sync {
    fn mac_address(&self) -> [u8; 6];
    /// Returns the maximum transmission unit (MTU) in bytes.
    fn mtu(&self) -> usize;

    /// Returns whether the OS enabled the interface.
    fn is_up(&self) -> bool;
    /// Returns whether the interface is linked to a peer.
    fn link_up(&self) -> bool;

    /// Sets whether the OS enabled the interface.
    fn set_up(&self, up: bool) -> Result<()>;
    /// Sets the maximum transmission unit (MTU) in bytes.
    fn set_mtu(&self, mtu: usize) -> Result<()>;

    /// Returns the number of packets available to read. After it returns 0, the next one
    /// calls `poll::notify` if the NIC has an interrupt line.
    fn rx_avail(&self) -> usize;
    /// Receives one packet into `buf`.
    ///
    /// Returns the number of bytes received.
    /// Must not consume the packet if `buf` is too small.
    fn rx_read(&self, buf: &mut [u8]) -> Result<usize>;
    /// Transmits one packet from `buf`.
    ///
    /// Returns the number of bytes transmitted.
    fn tx_write(&self, buf: &[u8]) -> Result<usize>;

    fn stats(&self) -> NetworkStats;
}

struct NetInterface {
    inter: Arc<dyn NetworkInterface>,
}

impl DataCtrlProtocol for NetInterface {
    fn ctrl_permisions(&self) -> fsp::Permissions {
        fsp::Permissions::from_octal(0o644)
    }

    fn ctrl_read(&self) -> Control {
        let mac = self.inter.mac_address();
        let mut res = Control::new();
        res.add(
            "mac",
            Some(&format!(
                "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
            )),
        );
        res.add("mtu", Some(&self.inter.mtu().to_string()));
        res.add(
            "state",
            Some(if self.inter.is_up() { "up" } else { "down" }),
        );
        res.add(
            "link",
            Some(if self.inter.link_up() { "up" } else { "down" }),
        );
        res.add(
            "rx_packets",
            Some(&self.inter.stats().rx_packets.to_string()),
        );
        res.add(
            "tx_packets",
            Some(&self.inter.stats().tx_packets.to_string()),
        );
        res.add("rx_bytes", Some(&self.inter.stats().rx_bytes.to_string()));
        res.add("tx_bytes", Some(&self.inter.stats().tx_bytes.to_string()));
        res.add("rx_errors", Some(&self.inter.stats().rx_errors.to_string()));
        res.add("tx_errors", Some(&self.inter.stats().tx_errors.to_string()));
        res.add(
            "rx_dropped",
            Some(&self.inter.stats().rx_dropped.to_string()),
        );
        res.add(
            "tx_dropped",
            Some(&self.inter.stats().tx_dropped.to_string()),
        );
        res
    }

    fn ctrl_write(&self, requests: Vec<ControlRequest>) -> Result<()> {
        for req in requests {
            match req.key.as_str() {
                "state" => {
                    if let Some(value) = req.value {
                        match value.as_str() {
                            "up" => self.inter.set_up(true)?,
                            "down" => self.inter.set_up(false)?,
                            _ => return Err(FileSystemError::InvalidArgument),
                        }
                    } else {
                        return Err(FileSystemError::InvalidArgument);
                    }
                }
                "mtu" => {
                    if let Some(value) = req.value {
                        let value = value
                            .parse::<usize>()
                            .map_err(|_| FileSystemError::InvalidArgument)?;
                        self.inter.set_mtu(value)?;
                    } else {
                        return Err(FileSystemError::InvalidArgument);
                    }
                }
                _ => return Err(FileSystemError::InvalidArgument),
            }
        }

        Ok(())
    }

    // !! NOTE !!
    // Differently from other devices, a network interface does not report the
    // available bytes to read on `daya_size`, but the number of packets available in the RX queue.
    fn data_size(&self) -> u64 {
        self.inter.rx_avail() as u64
    }

    fn data_poll(&self) -> u32 {
        let received = if self.inter.rx_avail() > 0 {
            POLL_IN
        } else {
            0
        };
        received | POLL_OUT
    }

    // A stream of packets, so the file position means nothing.
    fn data_read(&self, _offset: u64, buf: &mut [u8]) -> Result<usize> {
        loop {
            let seen = poll::changes();
            let n = self.inter.rx_read(buf)?;
            // 0 is end of file: only for a down interface or an empty buffer.
            if n > 0 || buf.is_empty() || !self.inter.is_up() {
                return Ok(n);
            }
            if self.inter.rx_avail() == 0 {
                let again = time::ticks() + time::duration_to_ticks(RX_POLL);
                poll::wait(seen, Some(again))?;
            }
        }
    }

    fn data_write(&self, _offset: u64, buf: &[u8]) -> Result<usize> {
        self.inter.tx_write(buf)
    }
}

static INTERFACES: RwLock<DeviceIndexingScheme<Arc<dyn NetworkInterface>>> =
    RwLock::new(DeviceIndexingScheme::new());

/// Returns all registered network interfaces.
pub fn nets() -> Vec<(String, Arc<dyn NetworkInterface>)> {
    INTERFACES
        .read()
        .entries()
        .map(|(name, inter)| (name.to_string(), inter.clone()))
        .collect()
}

/// Returns the network interface with the given name, if it exists.
pub fn find_net(name: &str) -> Option<Arc<dyn NetworkInterface>> {
    let name = name.strip_prefix("/dev/").unwrap_or(name);
    INTERFACES.read().get(name)
}

/// Register a network interface with the given name. The name must be unique and valid.
pub fn register_net(name: &str, inter: Arc<dyn NetworkInterface>) -> Result<String> {
    let net_interface = Arc::new(NetInterface {
        inter: inter.clone(),
    });
    let mut interfaces = INTERFACES.write();
    interfaces.register(name, "", inter, net_interface)
}
