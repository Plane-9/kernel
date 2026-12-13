// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![cfg_attr(not(test), no_main)]
#![feature(abi_x86_interrupt, allocator_ext)]

extern crate alloc;

mod arch;
mod console;
mod drivers;
mod exec;
mod fs;
mod input;
mod memory;
mod rng;
mod shell;
mod syscall;
mod task;
mod time;

use bootloader_api::BootInfo;
use plane9_fs::NodeData;
use x86_64::{VirtAddr, registers::control::Cr3};

use crate::{
    arch::{gdt, interrupts},
    drivers::framebuffer::{FontSize, FramebufferWriter},
    fs::Path,
};

pub fn halt_loop() -> ! {
    loop {
        // Halt the CPU until the next interrupt to save power
        // If we used NOP here, the CPU would continue executing instructions.
        // HLT will stop the CPU until the next interrupt, which is more efficient.
        x86_64::instructions::hlt();
    }
}

const ECHO_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/echo");
const EXEC_FAIL_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/execfail");
const WX_TEST_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/wxtest");
const REAP_TEST_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/reaptest");
const BIN_TABLE: &[(&str, &[u8])] = &[
    ("/bin/echo", ECHO_PROGRAM),
    ("/bin/execfail", EXEC_FAIL_PROGRAM),
    ("/bin/wxtest", WX_TEST_PROGRAM),
    ("/bin/reaptest", REAP_TEST_PROGRAM),
];

fn load_program(path: &str, data: &[u8]) {
    let path = Path::new(path).expect("invalid path");
    fs::create(
        &path,
        NodeData::File {
            size: Some(data.len() as u64),
        },
        0o777,
    )
    .expect("failed to create file");
    fs::write(&path, 0, data).expect("failed to write file");
}

pub fn main(boot_info: &'static mut BootInfo) {
    serial_println!("kernel main entered");
    // Initialize the Global Descriptor Table (GDT) and Interrupt Descriptor Table (IDT)
    gdt::init();
    interrupts::init(); // Load the IDT and set up the interrupt controller (currently the legacy PIC)
    arch::enable_page_protections();

    let Some(physical_memory_offset) = boot_info.physical_memory_offset.as_ref().copied() else {
        serial_println!(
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
        unsafe { memory::BootInfoFrameAllocator::init(&boot_info.memory_regions, phys_mem_offset) };

    memory::heap::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");
    serial_println!("heap initialized");

    memory::init_memory(memory::Memory {
        frames: frame_allocator,
        offset: phys_mem_offset,
        kernel_pml4: Cr3::read().0,
    });

    fs::init().expect("VFS initialization failed");
    serial_println!("vfs initialized: ramfs at /");

    fs::providers::dev::init().expect("devfs initialization failed");
    serial_println!("devfs initialized: /dev");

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
    let console = console::Console::new(writer);
    console.set_font_size(FontSize::Size20);
    console::init(console); // Initialize the global terminal for use in the kernel
    serial_println!("console initialized: {:?}", console::dimensions());

    // Print some messages to the terminal to demonstrate that it works
    // This is not the STD println! macro, but a custom implementation that writes to the terminal we just initialized
    println!("Hello from the kernel!, {}", colored!(31, "red text"));
    println!(
        "This is a terminal, or kind of, because it does not have any input handling! So cool, isn't it, right! Don't be afraid of this long message, because it will, hopefully, wrap around to the next line."
    );

    task::init();

    fs::providers::proc::init().expect("procfs initialization failed");
    serial_println!("procfs initialized: /proc");

    input::spawn_service();

    // Load programs on /bin
    let path = Path::root().join("bin");
    fs::create_dir(&path).expect("failed to create /bin");

    for (path, program) in BIN_TABLE {
        load_program(path, program);
    }

    task::spawn("init", || {
        let fds = task::fds();

        let std_path = Path::new("/dev/cons").expect("cons path invalid");

        let stdin = match fs::open(&std_path, fs::OpenOptions::new().read(true)) {
            Ok(file) => file,
            Err(err) => {
                serial_println!("Failed to open stdin: {}", err);
                return;
            }
        };
        let stdout = match fs::open(&std_path, fs::OpenOptions::new().write(true)) {
            Ok(file) => file,
            Err(err) => {
                serial_println!("Failed to open stdout: {}", err);
                return;
            }
        };

        {
            let mut fds = fds.lock();
            fds.insert(stdin);
            fds.insert(stdout);
            fds.dup_to(1, 2);
        }

        shell::Shell::new().expect("Failed to create shell").run();
    });
    // The boot task has nothing left to do; returning would halt without ever yielding.
    task::exit();
}

pub fn panic_handler(info: &core::panic::PanicInfo) -> ! {
    // On panic, we want to print the panic information to the serial port and then halt the CPU
    serial_println!("PANIC: {}", info);
    halt_loop();
}
