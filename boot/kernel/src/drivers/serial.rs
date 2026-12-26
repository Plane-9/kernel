use core::fmt::Write;

use uart_16550::{Config, Uart16550Tty, backend::PioBackend};

use crate::params::{self, Serial};

pub fn serial() -> Uart16550Tty<PioBackend> {
    // Connects to the serial port at 0x3F8 (COM1) with default configuration
    unsafe { Uart16550Tty::new_port(0x3F8, Config::default()) }
        .expect("should initialize serial device from valid config and valid port")
}

lazy_static::lazy_static! {
    static ref SERIAL: spin::Mutex<Uart16550Tty<PioBackend>> = spin::Mutex::new(serial());
}

#[doc(hidden)]
pub fn _serial_print(args: core::fmt::Arguments) {
    if params::get().serial == Serial::Off {
        return;
    }
    // Interrupts are disabled while the lock is held so an interrupt handler
    // that also logs to serial can never deadlock on it.
    x86_64::instructions::interrupts::without_interrupts(|| {
        let _ = SERIAL.lock().write_fmt(args);
    });
}

pub fn try_read_byte() -> Option<u8> {
    x86_64::instructions::interrupts::without_interrupts(|| {
        SERIAL.lock().inner_mut().try_receive_byte().ok()
    })
}

/// Prints to the serial port (COM1). Works before the framebuffer console is
/// initialized, which makes it the right choice inside exception handlers.
#[macro_export]
macro_rules! serial_print {
    ($($arg:tt)*) => {
        $crate::drivers::serial::_serial_print(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! serial_println {
    () => {
        $crate::serial_print!("\n")
    };
    ($($arg:tt)*) => {
        $crate::serial_print!("{}\n", core::format_args!($($arg)*))
    };
}
