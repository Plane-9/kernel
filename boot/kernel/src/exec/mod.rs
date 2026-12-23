use alloc::{sync::Arc, vec::Vec};
use fsp::FileSystemError;
use galadriel::PAGE_SIZE;
use vfs::Path;
use x86_64::{
    VirtAddr,
    structures::paging::{Page, PageTableFlags, Size4KiB, mapper::MapToError},
};

use crate::{
    arch::syscall::TrapFrame,
    fs,
    task::{self, FdTable},
};
use memory::space::{AddressSpace, MAP_BASE, USER_BASE, USER_END};

pub const USER_STACK_PAGES: u64 = 256;
pub const USER_STACK_TOP: u64 = USER_END; // exclusive, 16-byte aligned
const GUARD: u64 = 16 * PAGE_SIZE;
/// The most of the stack that arguments may take.
const MAX_STACK_IMAGE: u64 = 8 * PAGE_SIZE;
const STACK_BOTTOM: u64 = USER_STACK_TOP - USER_STACK_PAGES * PAGE_SIZE;

#[derive(Debug)]
pub enum ExecError {
    Elf(galadriel::ElfError),
    Map(MapToError<Size4KiB>),
    Io(FileSystemError),
    WritableExecutable,
    LoadFailed,
    OutsideUserWindow,
    NoMemory,
    ArgsTooBig,
    ArgsNotTerminated,
}

impl From<galadriel::ElfError> for ExecError {
    fn from(e: galadriel::ElfError) -> Self {
        Self::Elf(e)
    }
}

/// argc, the argv pointers and a null, the envp pointers and a null, then the `abi::aux`
/// pairs.
fn build_stack_image(
    args: &[u8],
    env: &[u8],
    tls: Option<galadriel::Tls>,
) -> Result<(u64, Vec<u8>), ExecError> {
    use abi::aux;

    if [args, env]
        .iter()
        .any(|s| s.last().is_some_and(|&b| b != 0))
    {
        return Err(ExecError::ArgsNotTerminated);
    }

    let envc = env.iter().filter(|&&b| b == 0).count();
    let argc = args.iter().filter(|&&b| b == 0).count();
    let args_len = u64::try_from(args.len() + env.len()).map_err(|_| ExecError::ArgsTooBig)?;
    let strings_start = USER_STACK_TOP
        .checked_sub(args_len)
        .ok_or(ExecError::ArgsTooBig)?;

    let mut table = Vec::new();
    table
        .try_reserve_exact(argc + envc + 13)
        .map_err(|_| ExecError::NoMemory)?;
    table.push(argc as u64);
    let mut arg_address = strings_start;
    for arg in args.split_inclusive(|&byte| byte == 0) {
        table.push(arg_address);
        arg_address += arg.len() as u64;
    }
    table.push(0);
    for var in env.split_inclusive(|&byte| byte == 0) {
        table.push(arg_address);
        arg_address += var.len() as u64;
    }
    table.push(0);
    if let Some(tls) = tls {
        table.extend([
            aux::TLS,
            tls.vaddr,
            aux::TLS_FILE_SIZE,
            tls.filesz,
            aux::TLS_SIZE,
            tls.memsz,
            aux::TLS_ALIGN,
            tls.align,
        ]);
    }
    table.extend([aux::END, 0]);

    let table_bytes = table.len() as u64 * 8;
    let sp = strings_start
        .checked_sub(table_bytes)
        .ok_or(ExecError::ArgsTooBig)?
        & !0xF;
    let stack_len = usize::try_from(USER_STACK_TOP - sp).map_err(|_| ExecError::ArgsTooBig)?;
    if sp < STACK_BOTTOM || stack_len as u64 > MAX_STACK_IMAGE {
        return Err(ExecError::ArgsTooBig);
    }

    let mut stack = Vec::new();
    stack
        .try_reserve_exact(stack_len)
        .map_err(|_| ExecError::NoMemory)?;
    stack.resize(stack_len, 0);
    for (slot, word) in stack.chunks_exact_mut(8).zip(&table) {
        slot.copy_from_slice(&word.to_le_bytes());
    }
    let strings_offset = (strings_start - sp) as usize;
    let (args_at, env_at) = stack[strings_offset..].split_at_mut(args.len());
    args_at.copy_from_slice(args);
    env_at.copy_from_slice(env);

    Ok((sp, stack))
}

fn write_stack(space: &AddressSpace, stack_pointer: u64, stack: &[u8]) -> Result<(), ExecError> {
    if !space.load_bytes(stack_pointer, stack) {
        return Err(ExecError::LoadFailed);
    }
    Ok(())
}

fn segment_flags(seg: &galadriel::Segment<'_>) -> Result<PageTableFlags, ExecError> {
    if seg.perms.write && seg.perms.exec {
        return Err(ExecError::WritableExecutable);
    }

    let mut flags = PageTableFlags::empty();
    if seg.perms.write {
        flags |= PageTableFlags::WRITABLE;
    }
    if !seg.perms.exec {
        flags |= PageTableFlags::NO_EXECUTE;
    }
    Ok(flags)
}

fn configure_space(space: &AddressSpace, elf: &galadriel::ProcessedElf) -> Result<(), ExecError> {
    for seg in &elf.segments {
        // Segments must sit below the mappings, leaving room for the heap.
        if seg.page_start() < USER_BASE || seg.page_end() > MAP_BASE - GUARD {
            return Err(ExecError::OutsideUserWindow);
        }
        segment_flags(seg)?;
    }

    for seg in &elf.segments {
        let flags = segment_flags(seg)?;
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

    // Heap grows up from the end of the image, stopping short of the mappings.
    space.set_heap(elf.image_end, MAP_BASE - GUARD);
    space.set_mappings(MAP_BASE, STACK_BOTTOM - GUARD);

    Ok(())
}

fn load_elf_space(elf: &galadriel::ProcessedElf) -> Result<AddressSpace, ExecError> {
    let space = AddressSpace::new().ok_or(ExecError::NoMemory)?;
    configure_space(&space, elf)?;
    for seg in &elf.segments {
        if !space.load_bytes(seg.vaddr, seg.data) {
            return Err(ExecError::LoadFailed);
        }
    }
    Ok(space)
}

pub(crate) struct PreparedImage {
    pub space: AddressSpace,
    pub entry_point: u64,
    pub stack_pointer: u64,
}

pub(crate) fn prepare_elf(
    image: &[u8],
    args: &[u8],
    env: &[u8],
) -> Result<PreparedImage, ExecError> {
    let elf = galadriel::process_elf(image)?;
    let (stack_pointer, stack) = build_stack_image(args, env, elf.tls)?;
    let space = load_elf_space(&elf)?;
    write_stack(&space, stack_pointer, &stack)?;
    Ok(PreparedImage {
        space,
        entry_point: elf.entry_point,
        stack_pointer,
    })
}

/// The environment of the first process.
const INIT_ENV: &[u8] = b"PATH=/bin\0";

/// Used by the kernel to start the first process.
pub fn spawn_elf(name: &str, image: Arc<[u8]>, args: Vec<u8>) -> Result<u64, ExecError> {
    let cons = Path::root().join("dev").join("cons");
    let mut fds = FdTable::new();
    fds.set(
        0,
        fs::open(&cons, fs::OpenOptions::new().read(true)).unwrap(),
    );
    fds.set(
        1,
        fs::open(&cons, fs::OpenOptions::new().write(true)).unwrap(),
    );
    fds.dup_to(1, 2);
    spawn_elf_with_fds(name, fds, image, args, INIT_ENV.to_vec())
}

pub fn spawn_elf_with_fds(
    name: &str,
    fds: FdTable,
    image: Arc<[u8]>,
    args: Vec<u8>,
    env: Vec<u8>,
) -> Result<u64, ExecError> {
    let prepared = prepare_elf(&image, &args, &env)?;
    drop(image);
    drop(args);
    drop(env);
    let PreparedImage {
        space,
        entry_point,
        stack_pointer,
    } = prepared;

    let space = Arc::try_new(space).map_err(|_| ExecError::NoMemory)?;
    let frame = TrapFrame::user(entry_point, stack_pointer);
    task::spawn_user_with_fds(name, space, fds, &frame).ok_or(ExecError::NoMemory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_image_contains_terminated_argv_and_null_envp() {
        let args = b"program\0one\0";
        let (sp, stack) = build_stack_image(args, b"", None).unwrap();
        let word =
            |index: usize| u64::from_le_bytes(stack[index * 8..index * 8 + 8].try_into().unwrap());
        let strings_start = USER_STACK_TOP - args.len() as u64;

        assert_eq!(sp & 0xF, 0);
        assert_eq!(word(0), 2);
        assert_eq!(word(1), strings_start);
        assert_eq!(word(2), strings_start + 8);
        assert_eq!(word(3), 0);
        assert_eq!(word(4), 0);
        assert_eq!((word(5), word(6)), (abi::aux::END, 0));
        assert_eq!(&stack[(strings_start - sp) as usize..], args);
    }

    #[test]
    fn stack_image_rejects_unterminated_or_excessive_arguments() {
        assert!(matches!(
            build_stack_image(b"missing nul", b"", None),
            Err(ExecError::ArgsNotTerminated)
        ));
        assert!(matches!(
            build_stack_image(&alloc::vec![0; 5000], b"", None),
            Err(ExecError::ArgsTooBig)
        ));
    }

    #[test]
    fn segment_permissions_are_final_and_never_wx() {
        let mut segment = galadriel::Segment {
            vaddr: USER_BASE,
            memsz: PAGE_SIZE,
            data: &[],
            perms: galadriel::Permissions {
                read: true,
                write: true,
                exec: false,
            },
        };
        let writable = segment_flags(&segment).unwrap();
        assert!(writable.contains(PageTableFlags::WRITABLE));
        assert!(writable.contains(PageTableFlags::NO_EXECUTE));

        segment.perms.write = false;
        segment.perms.exec = true;
        let executable = segment_flags(&segment).unwrap();
        assert!(!executable.contains(PageTableFlags::WRITABLE));
        assert!(!executable.contains(PageTableFlags::NO_EXECUTE));

        segment.perms.write = true;
        assert!(matches!(
            segment_flags(&segment),
            Err(ExecError::WritableExecutable)
        ));
    }
}

pub fn spawn_path(name: &str, path: &Path, args: &[&str]) -> Result<u64, ExecError> {
    let image: Arc<[u8]> = Arc::from(fs::read_to_end(path).map_err(|e| ExecError::Io(e))?);
    let mut argv = Vec::new();
    for arg in core::iter::once(name).chain(args.iter().copied()) {
        argv.extend_from_slice(arg.as_bytes());
        argv.push(0);
    }
    spawn_elf(name, image, argv)
}
