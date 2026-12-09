// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

mod console;
mod framebuffer;
mod gdt;
mod interrupts;

use bootloader_api::BootInfo;
use core::fmt::Write;
use uart_16550::{Config, Uart16550Tty, backend::PioBackend};

use crate::framebuffer::{FontSize, FramebufferWriter};

pub fn halt_loop() -> ! {
    loop {
        // Halt the CPU until the next interrupt to save power
        // If we used NOP here, the CPU would continue executing instructions.
        // HLT will stop the CPU until the next interrupt, which is more efficient.
        x86_64::instructions::hlt();
    }
}

pub fn main(boot_info: &'static mut BootInfo) {
    // Initialize the Global Descriptor Table (GDT) and Interrupt Descriptor Table (IDT)
    gdt::init();
    interrupts::init_idt();

    // Initialize the framebuffer and the terminal for output

    // Get the framebuffer (a linear matrix of pixels) from the boot information
    let framebuffer = boot_info
        .framebuffer
        .as_mut()
        .expect("Framebuffer not found");
    // The writer abstracts the framebuffer and provides methods to write text to it
    let mut writer = FramebufferWriter::new(framebuffer);
    writer.clear();

    // The Terminal provides a higher-level interface for writing text to the framebuffer, including handling colors and cursor position
    let terminal = console::Terminal::new(writer);
    terminal.set_font_size(FontSize::Size20);
    console::init(terminal); // Initialize the global terminal for use in the kernel

    // Print some messages to the terminal to demonstrate that it works
    // This is not the STD println! macro, but a custom implementation that writes to the terminal we just initialized
    println!("Hello from the kernel!, {}", colored!(31, "red text"));
    println!(
        "This is a terminal, or kind of, because it does not have any input handling! So cool, isn't it, right! Don't be afraid of this long message, because it will, hopefully, wrap around to the next line."
    );
}

fn serial() -> Uart16550Tty<PioBackend> {
    // Connects to the serial port at 0x3F8 (COM1) with default configuration
    unsafe { Uart16550Tty::new_port(0x3F8, Config::default()) }
        .expect("should initialize serial device from valid config and valid port")
}

pub fn panic_handler(info: &core::panic::PanicInfo) -> ! {
    // On panic, we want to print the panic information to the serial port and then halt the CPU
    let mut port = serial();
    writeln!(port, "PANIC: {}", info).unwrap();
    halt_loop();
}
