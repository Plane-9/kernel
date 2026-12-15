use alloc::vec::Vec;
use spin::Mutex;
use x86_64::instructions::{interrupts::without_interrupts, port::Port};

/// The two ports are one shared resource, so each access must hold this.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy)]
pub struct PciDevice {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor: u16,
    pub device: u16,
}

impl PciDevice {
    fn access<T>(&self, offset: u8, f: impl FnOnce(&mut Port<u32>) -> T) -> T {
        let address = 0x8000_0000
            | (self.bus as u32) << 16
            | (self.slot as u32) << 11
            | (self.func as u32) << 8
            | (offset & 0xFC) as u32;
        without_interrupts(|| {
            let _guard = LOCK.lock();
            unsafe {
                Port::<u32>::new(0xCF8).write(address);
                f(&mut Port::new(0xCFC))
            }
        })
    }

    pub fn read(&self, offset: u8) -> u32 {
        self.access(offset, |data| unsafe { data.read() })
    }

    pub fn write(&self, offset: u8, value: u32) {
        self.access(offset, |data| unsafe { data.write(value) })
    }

    /// Lets the device answer memory accesses and do DMA.
    pub fn enable(&self) {
        // The upper half is the status register; writing zeros leaves it alone.
        let command = self.read(0x04) & 0xFFFF;
        self.write(0x04, command | 1 << 1 | 1 << 2);
    }

    /// Physical address of a memory BAR; `None` for I/O or unused BARs.
    pub fn bar(&self, index: u8) -> Option<u64> {
        if index > 5 {
            return None;
        }
        let offset = 0x10 + index * 4;
        let low = self.read(offset);
        if low & 1 != 0 {
            return None;
        }
        let mut address = (low & !0xF) as u64;
        if (low >> 1) & 0b11 == 0b10 && index < 5 {
            address |= (self.read(offset + 4) as u64) << 32; // 64-bit BAR
        }
        (address != 0).then_some(address)
    }
}

/// Brute-force scan of every bus, slot and function.
pub fn scan() -> Vec<PciDevice> {
    let mut found = Vec::new();
    for bus in 0..=255u8 {
        for slot in 0..32 {
            for func in 0..8 {
                let mut dev = PciDevice {
                    bus,
                    slot,
                    func,
                    vendor: 0,
                    device: 0,
                };
                let id = dev.read(0x00);
                if id & 0xFFFF == 0xFFFF {
                    if func == 0 {
                        break; // empty slot
                    }
                    continue;
                }
                dev.vendor = id as u16;
                dev.device = (id >> 16) as u16;
                found.push(dev);
                // Bit 7 of the header type marks a multifunction device.
                if func == 0 && dev.read(0x0C) & (1 << 23) == 0 {
                    break;
                }
            }
        }
    }
    found
}
