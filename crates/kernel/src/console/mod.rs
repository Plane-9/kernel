// SPDX-License-Identifier: MPL-2.0

mod ansi;
mod colorize;
mod terminal;
pub use terminal::Terminal;

use core::fmt::Write;
use spin::Mutex;

static TERMINAL: Mutex<Option<Terminal>> = Mutex::new(None);

pub fn init(terminal: Terminal) {
    *TERMINAL.lock() = Some(terminal);
}

#[doc(hidden)]
pub fn _print(args: core::fmt::Arguments) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        if let Some(ref mut terminal) = *TERMINAL.lock() {
            terminal.write_fmt(args).unwrap();
        }
    });
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::console::_print(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => {
        $crate::print!("\n")
    };

    ($($arg:tt)*) => {
        $crate::print!("{}\n", core::format_args!($($arg)*))
    };
}
