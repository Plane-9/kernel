// SPDX-License-Identifier: MPL-2.0

//! Boot sequence.
//!
//! 0. parameters, from QEMU.
//! 1. cpu        GDT, IDT and page protections
//! 2. memory     heap, DMA pool, frame allocator
//! 3. console    framebuffer and screen logging.
//! 4. filesystem VFS root, then /dev (providers register into it).
//! 5. devices    virtio, then the PIT.
//! 6. tasks      scheduler, then interrupts on, then /proc.
//! 7. userland   /bin from the ramdisk, init as PID 1, then the input service.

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
    exec::{self, ExecError},
    fs::{self, providers::dev::disks},
    input, log,
    params::{self, Root},
    power, task,
};

pub fn main(boot_info: &'static mut BootInfo) -> ! {
    time::init(NonZeroU32::new(FREQUENCY_HZ).unwrap()).expect("time initialization failed");

    let BootInfo {
        framebuffer,
        memory_regions,
        physical_memory_offset,
        ramdisk_addr,
        ramdisk_len,
        ..
    } = boot_info;
    let offset = physical_memory_offset
        .into_option()
        .expect("physical memory offset not provided");
    let framebuffer = framebuffer.as_mut().expect("framebuffer not found");

    // SAFETY: the bootloader maps the ramdisk and keeps its frames out of the usable regions.
    let ramdisk = ramdisk_addr.into_option().map_or(&[][..], |addr| unsafe {
        core::slice::from_raw_parts(addr as *const u8, *ramdisk_len as usize)
    });

    params::init();
    init_cpu();
    init_memory(offset, memory_regions);
    init_console(framebuffer);
    params::report();
    init_filesystem();
    init_devices();
    init_tasks();
    start_userland(ramdisk)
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

fn start_userland(ramdisk: &[u8]) -> ! {
    install_bin(ramdisk);

    let root = root_spec();
    // `root=` is replaced by the resolved one.
    let args: Vec<&str> = params::text()
        .split_whitespace()
        .filter(|word| !word.starts_with("root="))
        .chain(root.as_deref())
        .collect();
    let path = params::get().init;
    let name = path.rsplit('/').next().unwrap_or(path);
    let init = Path::new(path)
        .map_err(ExecError::Io)
        .and_then(|path| exec::spawn_path(name, &path, &args))
        .unwrap_or_else(|e| panic!("failed to start {path}: {e:?}"));
    task::set_init(init);
    kok!("init started");

    // After init, so init is PID 1.
    input::spawn_service();

    let end = task::idle_until_exit(init);
    panic!("init ended: {end:?}");
}

fn root_spec() -> Option<String> {
    let name = match params::get().root {
        Root::Ram => return None,
        Root::Device(device) => String::from(device.strip_prefix("/dev/").unwrap_or(device)),
        Root::Auto => {
            let (name, _) = disks()
                .into_iter()
                .find(|(_, disk)| ext4::Ext4::probe(&**disk))?;
            kok!("root filesystem found on /dev/{}", name);
            name
        }
    };
    Some(format!("root=//:ext4/:/dev/{}", name))
}

fn install_bin(ramdisk: &[u8]) {
    let bin = Path::root().join("bin");
    fs::create_dir(&bin).expect("failed to create /bin");
    for entry in ustar::entries(ramdisk) {
        let entry = entry.expect("corrupt ramdisk");
        install_file(&bin.join(entry.name), entry.data);
    }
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
    if params::get().exit_on_panic {
        let _ = power::off(power::PANIC_STATUS);
    }
    halt_loop()
}
