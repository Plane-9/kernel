// SPDX-License-Identifier: MPL-2.0

mod spurious;

use pic8259::ChainedPics;
use spin::Mutex;
use x86_64::{
    instructions::interrupts::without_interrupts, structures::idt::InterruptDescriptorTable,
};

use super::irq::{IRQ_BASE, Irq};

/// Vector of IRQ0 after remapping. IRQs 0..8 land on PRIMARY_OFFSET..+8.
const PRIMARY_OFFSET: u8 = IRQ_BASE;
/// Vector of IRQ8 after remapping. IRQs 8..16 land on SECONDARY_OFFSET..+8.
const SECONDARY_OFFSET: u8 = PRIMARY_OFFSET + 8;

/// Primary PIC command port.
const PRIMARY_COMMAND_PORT: u16 = 0x20;
/// Secondary PIC command port.
const SECONDARY_COMMAND_PORT: u16 = 0xa0;
/// Non-specific End Of Interrupt command (OCW2).
const EOI: u8 = 0x20;

static PICS: Mutex<ChainedPics> =
    Mutex::new(unsafe { ChainedPics::new(PRIMARY_OFFSET, SECONDARY_OFFSET) });

/// The primary's line that the secondary is wired to.
const CASCADE: u8 = 2;

/// Remaps the PICs to `PRIMARY_OFFSET..SECONDARY_OFFSET + 8` and unmasks the IRQs we handle.
pub fn init() {
    let mut pics = PICS.lock();
    unsafe {
        pics.initialize();
        pics.write_masks(0b1111_1100, 0b1111_1111);
    }
}

pub fn register_handlers(idt: &mut InterruptDescriptorTable) {
    spurious::register_handlers(idt);
}

/// Acknowledges `irq` so the PIC can deliver further interrupts.
pub fn end_of_interrupt(irq: Irq) {
    notify_end_of_interrupt(irq.vector());
}

pub fn set_masked(irq: Irq, masked: bool) {
    let line = irq.line();
    without_interrupts(|| {
        let mut pics = PICS.lock();
        let [primary, secondary] = unsafe { pics.read_masks() };
        let mut masks = u16::from_le_bytes([primary, secondary]);
        if masked {
            masks |= 1 << line;
        } else {
            masks &= !(1 << line);
            if line >= 8 {
                masks &= !(1 << CASCADE);
            }
        }
        let [primary, secondary] = masks.to_le_bytes();
        unsafe { pics.write_masks(primary, secondary) };
    });
}

fn notify_end_of_interrupt(vector: u8) {
    unsafe { PICS.lock().notify_end_of_interrupt(vector) };
}
