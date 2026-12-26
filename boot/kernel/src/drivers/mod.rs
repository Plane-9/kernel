// SPDX-License-Identifier: MPL-2.0

//! Hardware device drivers.
//!
//! Drivers talk to the hardware and do the minimum inside their IRQ handlers:
//! read whatever the device produced, hand it off, acknowledge the IRQ.
//! They never decode, print or take locks shared with non-interrupt code;
//! that work belongs to the kernel-facing services built on top of them.
//!
//! - [`pit`]: the 8253/8254 Programmable Interval Timer (system tick).
//! - [`ps2_keyboard`]: the PS/2 keyboard (raw scancodes).
//! - [`pci_irq`]: the interrupt lines of PCI devices.
//! - [`serial`]: the COM1 UART, used for kernel logs.
//! - [`framebuffer`]: pixel output and font rendering.
//! - [`fw_cfg`]: files that QEMU passes to the kernel.
//! - [`debugcon`]: the debug console of QEMU.

pub mod debugcon;
pub mod framebuffer;
pub mod fw_cfg;
pub mod pci;
pub mod pci_irq;
pub mod pit;
pub mod ps2_keyboard;
pub mod serial;
pub mod virtio;

/// Initializes the drivers that need setup.
///
/// Call after `interrupts::init()` and before `interrupts::enable()`.
pub fn init() {
    pit::init();
}
