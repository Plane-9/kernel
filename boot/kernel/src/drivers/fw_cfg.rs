// SPDX-License-Identifier: MPL-2.0

//! The QEMU firmware configuration device, which passes named files to the guest.

use alloc::vec::Vec;
use x86_64::instructions::{interrupts::without_interrupts, port::Port};

const SELECTOR_PORT: u16 = 0x510;
const DATA_PORT: u16 = 0x511;

const SIGNATURE: u16 = 0x00;
const DIRECTORY: u16 = 0x19;

const NAME_LEN: usize = 56;

struct Entry {
    selector: u16,
    size: usize,
}

/// Returns whether the machine is QEMU, going by the signature of the device.
pub fn is_present() -> bool {
    without_interrupts(|| {
        select(SIGNATURE);
        read_array() == *b"QEMU"
    })
}

/// Returns the size of the file `name`, or `None` if there is no such file.
pub fn size(name: &str) -> Option<usize> {
    without_interrupts(|| find(name)).map(|entry| entry.size)
}

/// Reads the file `name` into `buf` and returns its length. Works before the heap exists.
/// Returns `None` if there is no such file or it does not fit.
pub fn read_into(name: &str, buf: &mut [u8]) -> Option<usize> {
    without_interrupts(|| {
        let entry = find(name)?;
        let buf = buf.get_mut(..entry.size)?;
        select(entry.selector);
        read(buf);
        Some(entry.size)
    })
}

/// Reads the whole file `name`, or returns `None` if there is no such file.
pub fn read_file(name: &str) -> Option<Vec<u8>> {
    let mut data = alloc::vec![0; size(name)?];
    read_into(name, &mut data)?;
    Some(data)
}

fn find(name: &str) -> Option<Entry> {
    if !is_present() {
        return None;
    }
    select(DIRECTORY);
    let count = u32::from_be_bytes(read_array());
    for _ in 0..count {
        let size = u32::from_be_bytes(read_array()) as usize;
        let selector = u16::from_be_bytes(read_array());
        let _reserved: [u8; 2] = read_array();
        let entry_name: [u8; NAME_LEN] = read_array();
        if entry_name.split(|&byte| byte == 0).next() == Some(name.as_bytes()) {
            return Some(Entry { selector, size });
        }
    }
    None
}

/// Selects an item and rewinds it.
fn select(item: u16) {
    // SAFETY: selecting an item only affects this device, and the port is unused elsewhere.
    unsafe { Port::new(SELECTOR_PORT).write(item) };
}

fn read(buf: &mut [u8]) {
    let mut data: Port<u8> = Port::new(DATA_PORT);
    for byte in buf {
        // SAFETY: reading only advances the position in the selected item.
        *byte = unsafe { data.read() };
    }
}

fn read_array<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    read(&mut bytes);
    bytes
}
