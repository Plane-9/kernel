use alloc::{sync::Arc, vec::Vec};
use galadriel::{ElfError::FileSizeExceedsMemSize, PAGE_SIZE};
use plane9_fs::Path;
use x86_64::{
    VirtAddr,
    structures::paging::{Page, PageTableFlags, Size4KiB, mapper::MapToError},
};

use crate::{
    arch, fs, memory::space::{AddressSpace, USER_BASE, USER_END}, task::{self, FdTable},
};

pub const USER_STACK_PAGES: u64 = 16;
pub const USER_STACK_TOP: u64 = USER_END; // exclusive, 16-byte aligned
const GUARD: u64 = 16 * PAGE_SIZE;
const STACK_BOTTOM: u64 = USER_STACK_TOP - USER_STACK_PAGES * PAGE_SIZE;

#[derive(Debug)]
pub enum ExecError {
    Elf(galadriel::ElfError),
    Map(MapToError<Size4KiB>),
    OutsideUserWindow,
    NoMemory,
    ArgsTooBig,
}

impl From<galadriel::ElfError> for ExecError {
    fn from(e: galadriel::ElfError) -> Self {
        Self::Elf(e)
    }
}

unsafe fn build_stack(top: u64, args: &[u8]) -> u64 {
    let argc = args.iter().filter(|&&b| b == 0).count() as u64;

    let strings_start = top - args.len() as u64;
    unsafe {
        core::ptr::copy_nonoverlapping(args.as_ptr(), strings_start as *mut u8, args.len());
    }

    let mut ptrs = Vec::with_capacity(argc as usize);
    let mut p = strings_start;
    for s in args.split(|&b| b == 0).take(argc as usize) {
        ptrs.push(p);
        p += s.len() as u64 + 1;
    }

    let words = 1 + argc + 1 + 1;
    let sp = (strings_start - words * 8) & !0xF;

    unsafe {
        let w = sp as *mut u64;
        w.write(argc);
        for (i, ptr) in ptrs.iter().enumerate() {
            w.add(1 + i).write(*ptr);
        }
        w.add(1 + argc as usize).write(0); // argv[argc] = NULL
        w.add(2 + argc as usize).write(0); // envp = NULL
    }
    sp
}

fn configure_space(space: &AddressSpace, elf: &galadriel::ProcessedElf) -> Result<(), ExecError> {
    for seg in &elf.segments {
        // Segments must sit inside the user slot and leave room for the heap guard and stack.
        if seg.page_start() < USER_BASE || seg.page_end() > STACK_BOTTOM - GUARD {
            return Err(ExecError::OutsideUserWindow);
        }
        let mut flags = PageTableFlags::WRITABLE; // temporarily, so the kernel can fill it
        if !seg.perms.exec {
            flags |= PageTableFlags::NO_EXECUTE;
        }
        for addr in (seg.page_start()..seg.page_end()).step_by(PAGE_SIZE as usize) {
            space
                .map(Page::containing_address(VirtAddr::new(addr)), flags)
                .map_err(ExecError::Map)?;
        }
    }

    for i in 1..=USER_STACK_PAGES {
        let addr = USER_STACK_TOP - i * PAGE_SIZE;
        space
            .map(
                Page::containing_address(VirtAddr::new(addr)),
                PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE,
            )
            .map_err(ExecError::Map)?;
    }

    // Heap grows up from the end of the image, stopping short of the stack.
    space.set_heap(elf.image_end, STACK_BOTTOM - GUARD);

    Ok(())
}

pub fn spawn_elf(name: &str, image: Arc<[u8]>, args: Vec<u8>) -> Result<u64, ExecError> {
    let elf = galadriel::process_elf(&image)?;

    let argc = args.iter().filter(|&&b| b == 0).count() as u64;
    let needed = args.len() as u64 + (3 + argc) * 8 + 16;
    if needed > USER_STACK_PAGES * PAGE_SIZE / 2 {
        return Err(ExecError::ArgsTooBig);
    }

    let space = AddressSpace::new().ok_or(ExecError::NoMemory)?;
    configure_space(&space, &elf)?;

    Ok(task::spawn_user(name, Arc::new(space), move || {
        // Already validated by the spawner, so this can't fail.
        let entry_point = {
            let elf = galadriel::process_elf(&image).unwrap();

            let cons_path = Path::root().join("dev").join("cons");
            let stdin = fs::open(&cons_path, fs::OpenOptions::new().read(true)).unwrap();
            let stdout = fs::open(&cons_path, fs::OpenOptions::new().write(true)).unwrap();
            {
                let fds = task::fds();
                let mut fds = fds.lock();
                fds.set(0, stdin);
                fds.set(1, stdout);
                fds.dup_to(1, 2);
            }

            // CR3 is already this task's, so the kernel can fill the pages directly.
            for seg in &elf.segments {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        seg.data.as_ptr(),
                        seg.vaddr as *mut u8,
                        seg.data.len(),
                    );
                }
            }

            elf.entry_point
        }; // `elf` and `image` are dropped here, before entering user mode.

        let stack = unsafe { build_stack(USER_STACK_TOP, &args) };

        drop(image); // drop the Arc so the kernel can reclaim the memory if needed
        drop(args);

        unsafe { arch::usermode::enter_user(entry_point, stack) };
    }))
}


pub fn spawn_elf_with_fds(name: &str, fds: FdTable, image: Arc<[u8]>, args: Vec<u8>) -> Result<u64, ExecError> {
    let elf = galadriel::process_elf(&image)?;

    let argc = args.iter().filter(|&&b| b == 0).count() as u64;
    let needed = args.len() as u64 + (3 + argc) * 8 + 16;
    if needed > USER_STACK_PAGES * PAGE_SIZE / 2 {
        return Err(ExecError::ArgsTooBig);
    }

    let space = AddressSpace::new().ok_or(ExecError::NoMemory)?;
    configure_space(&space, &elf)?;

    Ok(task::spawn_user_with_fds(name, Arc::new(space), fds, move || {
        // Already validated by the spawner, so this can't fail.
        let entry_point = {
            let elf = galadriel::process_elf(&image).unwrap();

            let cons_path = Path::root().join("dev").join("cons");
            let stdin = fs::open(&cons_path, fs::OpenOptions::new().read(true)).unwrap();
            let stdout = fs::open(&cons_path, fs::OpenOptions::new().write(true)).unwrap();
            {
                let fds = task::fds();
                let mut fds = fds.lock();
                fds.set(0, stdin);
                fds.set(1, stdout);
                fds.dup_to(1, 2);
            }

            // CR3 is already this task's, so the kernel can fill the pages directly.
            for seg in &elf.segments {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        seg.data.as_ptr(),
                        seg.vaddr as *mut u8,
                        seg.data.len(),
                    );
                }
            }

            elf.entry_point
        }; // `elf` and `image` are dropped here, before entering user mode.

        let stack = unsafe { build_stack(USER_STACK_TOP, &args) };

        drop(image); // drop the Arc so the kernel can reclaim the memory if needed
        drop(args);

        unsafe { arch::usermode::enter_user(entry_point, stack) };
    }))
}
