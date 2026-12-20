// SPDX-License-Identifier: MPL-2.0

//! Boot sequence.
//!
//! 1. cpu        GDT, IDT and page protections
//! 2. memory     heap, DMA pool, frame allocator
//! 3. console    framebuffer and screen logging.
//! 4. filesystem VFS root, then /dev (providers register into it).
//! 5. devices    virtio, then the PIT.
//! 6. tasks      scheduler, then interrupts on, then /proc.
//! 7. userland   /bin, init as PID 1, then the input service.

use core::{
    num::NonZeroU32,
    sync::atomic::{AtomicBool, Ordering},
};

use alloc::{format, string::String, vec::Vec};
use bootloader_api::{
    BootInfo,
    info::{FrameBuffer, MemoryRegions},
};
use fsp::NodeData;
use vfs::Path;
use x86_64::{VirtAddr, registers::control::Cr3};

use crate::{
    arch::{self, gdt, interrupts},
    cons,
    drivers::{self, framebuffer::FramebufferWriter, pit::FREQUENCY_HZ, virtio},
    exec,
    fs::{self, providers::dev::disks},
    input, log, task,
};

pub fn main(boot_info: &'static mut BootInfo) -> ! {
    time::init(NonZeroU32::new(FREQUENCY_HZ).unwrap()).expect("time initialization failed");

    let BootInfo {
        framebuffer,
        memory_regions,
        physical_memory_offset,
        ..
    } = boot_info;
    let offset = physical_memory_offset
        .into_option()
        .expect("physical memory offset not provided");
    let framebuffer = framebuffer.as_mut().expect("framebuffer not found");

    init_cpu();
    init_memory(offset, memory_regions);
    init_console(framebuffer);
    init_filesystem();
    init_devices();
    init_tasks();
    start_userland()
}

fn init_cpu() {
    gdt::init();
    interrupts::init(); // Load the IDT and set up the interrupt controller (legacy PIC)
    arch::enable_page_protections();
    arch::fpu::init();
}

fn init_memory(offset: u64, memory_regions: &'static MemoryRegions) {
    let phys_mem_offset = VirtAddr::new(offset);
    unsafe { memory::init_pages(memory_regions, phys_mem_offset) };
    let (free, _) = memory::stats();
    kok!("heap initialized, {} MiB free", free >> 20);

    virtio::init_dma_pool(memory::reserve_dma());

    memory::init_memory(memory::Memory {
        frames: memory::Frames,
        offset: phys_mem_offset,
        kernel_pml4: Cr3::read().0,
    });
}

fn init_console(framebuffer: &'static mut FrameBuffer) {
    let mut writer = FramebufferWriter::new(framebuffer);
    writer.clear();

    cons::init(writer);
    cons::set_font_size(20);
    log::enable_console();
    kok!("console initialized");
}

fn init_filesystem() {
    fs::init().expect("VFS initialization failed");
    kok!("vfs initialized with ramfs at /");

    fs::providers::dev::init().expect("dev initialization failed");
    kok!("dev initialized at /dev");
}

fn init_devices() {
    virtio::register_all(); // needs /dev
    drivers::init(); // programs the PIT tick rate before any IRQ can fire
}

fn init_tasks() {
    task::init();
    // After the IDT, PIC and drivers, and after the scheduler exists.
    interrupts::enable();

    fs::providers::proc::init().expect("proc initialization failed");
    kok!("proc initialized at /proc");
}

fn start_userland() -> ! {
    install_bin();

    let root = root_spec();
    let args: Vec<&str> = root.iter().map(String::as_str).collect();
    let init = exec::spawn_path("init", &Path::new("/bin/init").unwrap(), &args)
        .expect("failed to spawn init");
    kok!("init started");

    // After init, so init is PID 1.
    input::spawn_service();

    let code = task::idle_until_exit(init);
    panic!("init exited: {code:?}");
}

fn root_spec() -> Option<String> {
    let (name, _) = disks()
        .into_iter()
        .find(|(_, disk)| ext4::Ext4::probe(&**disk))?;
    kok!("root filesystem found on /dev/{}", name);
    Some(format!("root=//:ext4/:/dev/{}", name))
}

// !! Test suite for the libc userland programs. !!
// This will be REMOVED as soon as possible.
// const HELLO_PROGRAM: &[u8] = include_bytes!("../../../../libc/build/hello");
// const NANO_PROGRAM: &[u8] = include_bytes!("../../../../libc/build/nano/src/nano");

/// Copies the embedded user programs into /bin.
fn install_bin() {
    let bin = Path::root().join("bin");
    fs::create_dir(&bin).expect("failed to create /bin");
    for (name, program) in userbin::PROGRAMS {
        install_file(&bin.join(name), program);
    }

    // install_file(&bin.join("hello"), HELLO_PROGRAM);
    // install_file(&bin.join("nano"), NANO_PROGRAM);
}

fn install_file(path: &Path, data: &[u8]) {
    fs::create(
        path,
        NodeData::File {
            size: Some(data.len() as u64),
        },
        0o777,
    )
    .expect("failed to create file");
    fs::write(path, 0, data).expect("failed to write file");
}

pub fn halt_loop() -> ! {
    loop {
        // HLT stops the CPU until the next interrupt, which is cheaper than spinning on NOP.
        x86_64::instructions::hlt();
    }
}

static PANICKING: AtomicBool = AtomicBool::new(false);

pub fn panic_handler(info: &core::panic::PanicInfo) -> ! {
    x86_64::instructions::interrupts::disable();
    // Prevents double panics
    if !PANICKING.swap(true, Ordering::SeqCst) {
        log::panic(info);
    }
    halt_loop()
}
