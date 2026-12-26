// SPDX-License-Identifier: MPL-2.0

//! Kernel parameters: `key=value` words that QEMU passes through `fw_cfg`.
//!
//! - `serial=all|log|off`: what goes to the serial port. `log` leaves the terminal out.
//! - `debugcon=on|off`: copies the terminal to the debug console of QEMU.
//! - `init=PATH`: the first program.
//! - `root=ram|DEVICE`: `ram` ignores the disks and stays on the ramdisk.
//! - `panic=halt|exit`: `exit` ends QEMU with a failure.
//!
//! The last word wins when a key is repeated.

use spin::Once;

use crate::drivers::fw_cfg;

const FILE: &str = "opt/plane9/cmdline";
const MAX_LEN: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Serial {
    All,
    Log,
    Off,
}

#[derive(Clone, Copy)]
pub enum Root {
    /// The first disk with a known filesystem, or the ramdisk without one.
    Auto,
    Ram,
    Device(&'static str),
}

#[derive(Clone, Copy)]
pub struct Params {
    pub serial: Serial,
    pub debugcon: bool,
    pub init: &'static str,
    pub root: Root,
    pub exit_on_panic: bool,
}

const DEFAULT: Params = Params {
    serial: Serial::All,
    debugcon: false,
    init: "/bin/init",
    root: Root::Auto,
    exit_on_panic: false,
};

struct Text {
    bytes: [u8; MAX_LEN],
    len: usize,
}

static TEXT: Once<Text> = Once::new();
static PARAMS: Once<Params> = Once::new();

/// Reads the parameters. Works before the heap exists.
pub fn init() {
    TEXT.call_once(|| {
        let mut bytes = [0; MAX_LEN];
        let len = fw_cfg::read_into(FILE, &mut bytes).unwrap_or(0);
        Text { bytes, len }
    });
    PARAMS.call_once(|| parse(text(), |_| {}));
}

/// Returns the parameters, which are the defaults until `init` runs.
pub fn get() -> Params {
    PARAMS.get().copied().unwrap_or(DEFAULT)
}

/// Returns the parameters as they were given.
pub fn text() -> &'static str {
    TEXT.get()
        .and_then(|text| core::str::from_utf8(&text.bytes[..text.len]).ok())
        .unwrap_or_default()
}

/// Logs the parameters, and warns about those that were ignored.
pub fn report() {
    match fw_cfg::size(FILE) {
        None => return,
        Some(size) if size > MAX_LEN => {
            return kwarn!("parameters ignored: longer than {MAX_LEN} bytes");
        }
        Some(size) if size > 0 && text().is_empty() => {
            return kwarn!("parameters ignored: not valid UTF-8");
        }
        Some(_) => kinfo!("parameters: {}", text().trim()),
    }
    parse(text(), |word| kwarn!("unknown parameter: {word}"));
}

fn parse(text: &'static str, mut unknown: impl FnMut(&str)) -> Params {
    let mut params = DEFAULT;
    for word in text.split_whitespace() {
        match word.split_once('=').unwrap_or((word, "")) {
            ("serial", "all") => params.serial = Serial::All,
            ("serial", "log") => params.serial = Serial::Log,
            ("serial", "off") => params.serial = Serial::Off,
            ("debugcon", "on") => params.debugcon = true,
            ("debugcon", "off") => params.debugcon = false,
            ("init", path) if path.starts_with('/') => params.init = path,
            ("root", "ram") => params.root = Root::Ram,
            ("root", device) if !device.is_empty() => params.root = Root::Device(device),
            ("panic", "halt") => params.exit_on_panic = false,
            ("panic", "exit") => params.exit_on_panic = true,
            _ => unknown(word),
        }
    }
    params
}
