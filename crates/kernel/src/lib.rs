// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![cfg_attr(not(test), no_main)]
#![feature(abi_x86_interrupt, allocator_ext)]

extern crate alloc;

#[macro_use]
mod log;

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

use alloc::sync::Arc;
use bootloader_api::{BootInfo, info::MemoryRegions};
use plane9_fs::NodeData;
use x86_64::{VirtAddr, registers::control::Cr3};

use crate::{
    arch::{gdt, interrupts},
    drivers::framebuffer::{FontSize, FramebufferWriter},
    fs::Path,
    shell::Shell,
};

pub fn halt_loop() -> ! {
    loop {
        // Halt the CPU until the next interrupt to save power
        // If we used NOP here, the CPU would continue executing instructions.
        // HLT will stop the CPU until the next interrupt, which is more efficient.
        x86_64::instructions::hlt();
    }
}

const INIT_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/init");
const SH_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/sh");
const ECHO_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/echo");
const CAT_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/cat");
const LS_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/ls");
const TAIL_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/tail");
const HEAD_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/head");
const XXD_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/xxd");
const CLEAR_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/clear");
const HELP_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/help");
const MKDIR_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/mkdir");
const PWD_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/pwd");
const RM_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/rm");
const TOUCH_PROGRAM: &[u8] = include_bytes!("../../../target/userbin/touch");
const BIN_TABLE: &[(&str, &[u8])] = &[
    ("/bin/init", INIT_PROGRAM),
    ("/bin/sh", SH_PROGRAM),
    ("/bin/echo", ECHO_PROGRAM),
    ("/bin/cat", CAT_PROGRAM),
    ("/bin/ls", LS_PROGRAM),
    ("/bin/tail", TAIL_PROGRAM),
    ("/bin/head", HEAD_PROGRAM),
    ("/bin/xxd", XXD_PROGRAM),
    ("/bin/clear", CLEAR_PROGRAM),
    ("/bin/help", HELP_PROGRAM),
    ("/bin/mkdir", MKDIR_PROGRAM),
    ("/bin/pwd", PWD_PROGRAM),
    ("/bin/rm", RM_PROGRAM),
    ("/bin/touch", TOUCH_PROGRAM),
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
    kinfo!("kernel main entered");
    // Initialize the Global Descriptor Table (GDT) and Interrupt Descriptor Table (IDT)
    gdt::init();
    interrupts::init(); // Load the IDT and set up the interrupt controller (currently the legacy PIC)
    arch::enable_page_protections();

    let BootInfo {
        framebuffer,
        memory_regions,
        physical_memory_offset,
        ..
    } = boot_info;

    let offset = physical_memory_offset
        .into_option()
        .expect("physical memory offset not provided");
    start_memory(offset, memory_regions);

    let framebuffer = framebuffer.as_mut().expect("framebuffer not found");
    start_console(framebuffer);
    log::enable_console();

    fs::init().expect("VFS initialization failed");
    kok!("vfs initialized: ramfs at /");

    fs::providers::dev::init().expect("devfs initialization failed");
    kok!("devfs initialized: /dev");

    drivers::init(); // Program the PIT tick rate before any IRQ can fire

    interrupts::enable(); // Enable interrupts **after** the IDT, PIC and drivers are set up

    task::init();

    fs::providers::proc::init().expect("procfs initialization failed");
    kok!("procfs initialized: /proc");

    input::spawn_service();

    // Load programs on /bin
    let path = Path::root().join("bin");
    fs::create_dir(&path).expect("failed to create /bin");

    for (path, program) in BIN_TABLE {
        load_program(path, program);
    }

    // task::spawn("init", || {
    //     let fds = task::fds();

    //     let std_path = Path::new("/dev/cons").expect("cons path invalid");

    //     let stdin = match fs::open(&std_path, fs::OpenOptions::new().read(true)) {
    //         Ok(file) => file,
    //         Err(err) => {
    //             serial_println!("Failed to open stdin: {}", err);
    //             return;
    //         }
    //     };
    //     let stdout = match fs::open(&std_path, fs::OpenOptions::new().write(true)) {
    //         Ok(file) => file,
    //         Err(err) => {
    //             serial_println!("Failed to open stdout: {}", err);
    //             return;
    //         }
    //     };

    //     {
    //         let mut fds = fds.lock();
    //         fds.insert(stdin);
    //         fds.insert(stdout);
    //         fds.dup_to(1, 2);
    //     }

    //     shell::Shell::new().expect("Failed to create shell").run();
    // });

    let image = Arc::from(INIT_PROGRAM);
    let args = b"init\0";
    let pid = exec::spawn_elf("init", image, args.to_vec()).expect("failed to spawn init");
    let code = task::wait(pid);
    panic!("init exited: {code:?}");
}

pub fn panic_handler(info: &core::panic::PanicInfo) -> ! {
    // On panic, we want to print the panic information to the serial port and then halt the CPU
    log::panic(info);
    halt_loop();
}

fn start_memory(offset: u64, memory_regions: &'static MemoryRegions) {
    let phys_mem_offset = VirtAddr::new(offset);
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    let mut frame_allocator =
        unsafe { memory::BootInfoFrameAllocator::init(memory_regions, phys_mem_offset) };

    memory::heap::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");
    kok!("heap initialized");

    memory::init_memory(memory::Memory {
        frames: frame_allocator,
        offset: phys_mem_offset,
        kernel_pml4: Cr3::read().0,
    });
}

fn start_console(framebuffer: &'static mut bootloader_api::info::FrameBuffer) {
    let mut writer = FramebufferWriter::new(framebuffer);
    writer.clear();

    // The Terminal provides a higher-level interface for writing text to the framebuffer, including handling colors and cursor position
    let console = console::Console::new(writer);
    console.set_font_size(FontSize::Size20);
    console::init(console); // Initialize the global terminal for use in the kernel
    kok!("console initialized: {:?}", console::dimensions());
}
