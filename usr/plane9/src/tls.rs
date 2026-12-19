//! Thread-local storage, laid out as x86-64 code expects: each thread's copy of the PT_TLS
//! template ends at its thread pointer, which points at a `Tcb` whose first word points
//! to itself.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use abi::{aux, mmap_prot};

use crate::{error::Result, raw};

#[repr(C)]
struct Tcb {
    this: *const Tcb,
    panicking: AtomicBool,
}

static TEMPLATE: AtomicU64 = AtomicU64::new(0);
static FILE_SIZE: AtomicU64 = AtomicU64::new(0);
static SIZE: AtomicU64 = AtomicU64::new(0);
static ALIGN: AtomicU64 = AtomicU64::new(1);
static READY: AtomicBool = AtomicBool::new(false);

fn align_up(n: u64, align: u64) -> u64 {
    (n + align - 1) & !(align - 1)
}

/// Bytes from the start of a block to the thread pointer: the template sits right below it.
fn offset() -> u64 {
    align_up(SIZE.load(Ordering::Relaxed), ALIGN.load(Ordering::Relaxed))
}

fn tp_align() -> u64 {
    ALIGN.load(Ordering::Relaxed).max(align_of::<Tcb>() as u64)
}

/// Bytes `init_block` needs, from any address.
pub(crate) fn block_size() -> u64 {
    offset() + tp_align() + size_of::<Tcb>() as u64
}

/// Lays out a thread's storage at `block`, `block_size()` bytes, and returns its thread pointer.
pub(crate) unsafe fn init_block(block: u64) -> u64 {
    let tp = align_up(block + offset(), tp_align());
    let data = (tp - offset()) as *mut u8;
    let file_size = FILE_SIZE.load(Ordering::Relaxed) as usize;
    unsafe {
        if file_size > 0 {
            let template = TEMPLATE.load(Ordering::Relaxed) as *const u8;
            core::ptr::copy_nonoverlapping(template, data, file_size);
        }
        core::ptr::write_bytes(data.add(file_size), 0, offset() as usize - file_size);
        (tp as *mut Tcb).write(Tcb {
            this: tp as *const Tcb,
            panicking: AtomicBool::new(false),
        });
    }
    tp
}

pub(crate) fn init_main() {
    if let (Some(template), Some(file_size), Some(size), Some(align)) = (
        crate::env::aux(aux::TLS),
        crate::env::aux(aux::TLS_FILE_SIZE),
        crate::env::aux(aux::TLS_SIZE),
        crate::env::aux(aux::TLS_ALIGN),
    ) {
        TEMPLATE.store(template, Ordering::Relaxed);
        FILE_SIZE.store(file_size, Ordering::Relaxed);
        SIZE.store(size, Ordering::Relaxed);
        ALIGN.store(align.max(1), Ordering::Relaxed);
    }
    if let Err(e) = setup_main() {
        crate::sys::exit(100 + e.0 as i32);
    }
    READY.store(true, Ordering::SeqCst);
}

fn setup_main() -> Result<()> {
    let block = raw::mmap(block_size(), mmap_prot::READ | mmap_prot::WRITE)?;
    raw::set_tls(unsafe { init_block(block) })
}

/// The calling thread's panic guard.
pub(crate) fn panicking() -> &'static AtomicBool {
    static EARLY: AtomicBool = AtomicBool::new(false);
    if !READY.load(Ordering::SeqCst) {
        return &EARLY;
    }
    let tcb: *const Tcb;
    unsafe {
        core::arch::asm!("mov {}, fs:0", out(reg) tcb, options(nostack, readonly, preserves_flags));
        &(*tcb).panicking
    }
}
