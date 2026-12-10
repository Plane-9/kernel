// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;

mod allocator;
mod console;
mod drivers;
mod framebuffer;
mod gdt;
mod interrupts;
mod keyboard;
mod memory;
mod serial;

use core::sync::atomic::{AtomicI16, Ordering};

use alloc::{boxed::Box, string::String, vec};
use bootloader_api::BootInfo;
use x86_64::VirtAddr;

use crate::{
    framebuffer::{FontSize, FramebufferWriter}, keyboard::{Key, Keyboard},
};

pub fn halt_loop() -> ! {
    loop {
        // Halt the CPU until the next interrupt to save power
        // If we used NOP here, the CPU would continue executing instructions.
        // HLT will stop the CPU until the next interrupt, which is more efficient.
        x86_64::instructions::hlt();
    }
}

pub fn handle_command(command: &str) {
    match command.trim() {
        "help" => println!("Ninguem vem te ajudar, desista dos seus sonhso e morra!!"),
        "clear" => console::clear(),
        c => println!("Command not found: {}", c)
    }
}

pub fn shell() {
    let mut input_buffer: String = String::from("");
    loop {
        print!("{}", colored!(31, " > "));
        loop {
            let key = match Keyboard::wait_for_key() {
                Ok(key) => key,
                Err(error) => {
                    serial_println!("Keyboard input error: {:?}", error);
                    continue;
                }
            };
            
            match key {
                Key::Enter => {
                    print!("\n");
                    handle_command(&input_buffer[..]);
                    input_buffer.clear();
                    break;
                }
                Key::Backspace => {
                    // println!("You pressed Backspace!");
                    if input_buffer.len() > 0 {
                        console::backspace();
                    }
                    input_buffer.pop();
                }
                k if k.is_printable() => {
                    input_buffer.push(k.as_char().unwrap());
                    print!("{}", k);
                }
                _ => {}
            }
        }
    }
}

pub fn main(boot_info: &'static mut BootInfo) {
    serial_println!("kernel main entered");
    // Initialize the Global Descriptor Table (GDT) and Interrupt Descriptor Table (IDT)
    gdt::init();
    interrupts::init(); // Load the IDT and set up the interrupt controller (currently the legacy PIC)

    let Some(physical_memory_offset) = boot_info.physical_memory_offset.as_ref().copied() else {
        println!(
            "{}",
            colored!(
                31,
                "[ERROR] Physical memory offset not provided by bootloader!"
            )
        );
        return;
    };

    let phys_mem_offset = VirtAddr::new(physical_memory_offset);
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    let mut frame_allocator =
        unsafe { memory::BootInfoFrameAllocator::init(&boot_info.memory_regions) };

    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");
    serial_println!("heap initialized");

    drivers::init(); // Program the PIT tick rate before any IRQ can fire

    interrupts::enable(); // Enable interrupts **after** the IDT, PIC and drivers are set up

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
    serial_println!("terminal initialized: {:?}", console::dimensions());

    // Print some messages to the terminal to demonstrate that it works
    // This is not the STD println! macro, but a custom implementation that writes to the terminal we just initialized
    println!("Hello from the kernel!, {}", colored!(31, "red text"));
    serial_println!(
        "first line complete: cursor={:?}, char={:?}",
        console::cursor_position(),
        console::get_char(0, 0)
    );
    println!(
        "This is a terminal, or kind of, because it does not have any input handling! So cool, isn't it, right! Don't be afraid of this long message, because it will, hopefully, wrap around to the next line."
    );

    shell();
}

pub fn panic_handler(info: &core::panic::PanicInfo) -> ! {
    // On panic, we want to print the panic information to the serial port and then halt the CPU
    serial_println!("PANIC: {}", info);
    halt_loop();
}
