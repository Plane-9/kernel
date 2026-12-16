use core::{
    fmt,
    sync::atomic::{AtomicBool, Ordering},
};
use x86_64::instructions::interrupts::{self, without_interrupts};

use crate::{
    colored,
    time::{self, TICKS_PER_SECOND},
};

static CONSOLE_READY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
pub enum Level {
    Debug,
    Info,
    Ok,
    Warn,
    Error,
}

impl Level {
    /// Padded to the same width so messages line up.
    fn tag(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG ",
            Level::Info => " INFO ",
            Level::Ok => "  OK  ",
            Level::Warn => " WARN ",
            Level::Error => "ERROR ",
        }
    }
}

/// Call once, right after `console::init`.
pub fn enable_console() {
    CONSOLE_READY.store(true, Ordering::Release);
}

pub fn log(level: Level, args: fmt::Arguments) {
    let tag = level.tag();
    let ticks = time::ticks();
    let secs = ticks / TICKS_PER_SECOND;
    let ms = (ticks % TICKS_PER_SECOND) * 1000 / TICKS_PER_SECOND;

    without_interrupts(|| {
        crate::serial_println!("[{secs:5}.{ms:03}] [{tag}] {args}");
        if !CONSOLE_READY.load(Ordering::Acquire) {
            return;
        }
        let show = |tag: fmt::Arguments| {
            crate::println!("[{secs:5}.{ms:03}] [{tag}] {args}");
        };
        match level {
            Level::Debug => show(colored!("36", tag)),
            Level::Info => show(colored!("34", tag)),
            Level::Ok => show(colored!("32", tag)),
            Level::Warn => show(colored!("33", tag)),
            Level::Error => show(colored!("31", tag)),
        }
    });
}

pub fn panic(info: &core::panic::PanicInfo) {
    interrupts::disable();
    crate::serial_println!("[PANIC] {info}");
    if CONSOLE_READY.swap(false, Ordering::AcqRel) {
        crate::println!("\n{} {info}", colored!("31", "[PANIC]"));
    }
}

#[macro_export]
macro_rules! kdebug {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            $crate::log::log($crate::log::Level::Debug, format_args!($($arg)*))
        }
    };
}

#[macro_export]
macro_rules! kinfo {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Info, format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! kok {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Ok, format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! kwarn {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Warn, format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! kerror {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Error, format_args!($($arg)*)) };
}
