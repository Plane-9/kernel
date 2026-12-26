// SPDX-License-Identifier: MPL-2.0

//! Input devices, decoded into kernel-level events.

pub mod keyboard;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub use keyboard::{Key, Keyboard};

use core::time::Duration;

use crate::{cons, drivers::serial, task};
use keyboard::{KEYBOARD_HANDLER, KEYBOARD_WAIT};

/// The process group Ctrl+C interrupts; 0 when the reader of the console is in front.
static FOREGROUND: AtomicU64 = AtomicU64::new(0);

pub fn foreground() -> u64 {
    FOREGROUND.load(Ordering::Relaxed)
}

pub fn set_foreground(group: u64) {
    FOREGROUND.store(group, Ordering::Relaxed);
}

/// Whether Ctrl+C interrupts the foreground group, or is read like any other key.
static SIGNALS: AtomicBool = AtomicBool::new(true);

pub fn signals() -> bool {
    SIGNALS.load(Ordering::Relaxed)
}

pub fn set_signals(on: bool) {
    SIGNALS.store(on, Ordering::Relaxed);
}

/// Decodes scancodes, and bytes from the serial port, into keys.
pub fn spawn_service() {
    task::spawn("input", || {
        loop {
            let decoded = KEYBOARD_WAIT.wait_until(|| KEYBOARD_HANDLER.lock().next_key());
            if let Ok(Ok(key)) = decoded {
                deliver(key);
            }
        }
    });
    task::spawn("serial", || {
        let mut decoder = SerialDecoder::default();
        loop {
            while let Some(byte) = serial::try_read_byte() {
                if let Some(key) = decoder.push(byte) {
                    deliver(key);
                }
            }
            task::sleep(SERIAL_POLL);
        }
    });
}

/// Ctrl+C interrupts the foreground group instead, if any.
fn deliver(key: Key) {
    if key == Key::Control('c') && signals() && interrupt_foreground() {
        return;
    }
    keyboard::push_key(key);
}

const SERIAL_POLL: Duration = Duration::from_millis(10);

#[derive(Default)]
struct SerialDecoder {
    utf8: Vec<u8>,
    escape: Escape,
    last_cr: bool,
}

#[derive(Default, PartialEq)]
enum Escape {
    #[default]
    None,
    Started,
    Csi,
}

impl SerialDecoder {
    fn push(&mut self, byte: u8) -> Option<Key> {
        let last_cr = core::mem::replace(&mut self.last_cr, byte == b'\r');
        match self.escape {
            Escape::Started if byte == b'[' => {
                self.escape = Escape::Csi;
                return None;
            }
            Escape::Started => self.escape = Escape::None,
            Escape::Csi => {
                self.escape = Escape::None;
                return match byte {
                    b'A' => Some(Key::UpArrow),
                    b'B' => Some(Key::DownArrow),
                    b'C' => Some(Key::RightArrow),
                    b'D' => Some(Key::LeftArrow),
                    _ => None,
                };
            }
            Escape::None => {}
        }
        if byte >= 0x80 || !self.utf8.is_empty() {
            self.utf8.push(byte);
            return match core::str::from_utf8(&self.utf8) {
                Ok(text) => {
                    let c = text.chars().next();
                    self.utf8.clear();
                    c.map(Key::Char)
                }
                Err(e) if e.error_len().is_some() || self.utf8.len() >= 4 => {
                    self.utf8.clear();
                    None
                }
                Err(_) => None,
            };
        }
        match byte {
            // A terminal sends `\r`, a pipe `\n`; `\r\n` is one line.
            b'\n' if last_cr => None,
            b'\r' | b'\n' => Some(Key::Enter),
            b'\t' => Some(Key::Tab),
            0x08 | 0x7f => Some(Key::Backspace),
            0x1b => {
                self.escape = Escape::Started;
                None
            }
            1..=26 => Some(Key::Control((b'a' + byte - 1) as char)),
            0x20..=0x7e => Some(Key::Char(byte as char)),
            _ => None,
        }
    }
}

/// How many times Ctrl+C interrupted the foreground group.
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);

pub fn interrupts() -> u64 {
    INTERRUPTS.load(Ordering::Relaxed)
}

/// Posts `interrupt` to the foreground group. False if no process got it.
fn interrupt_foreground() -> bool {
    let group = foreground();
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    if group == 0 || task::note::post_group(group, "interrupt") == 0 {
        return false;
    }
    keyboard::clear_keys();
    cons::write_terminal(format_args!("^C\n"));
    true
}
