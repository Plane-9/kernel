core::arch::global_asm!(
    ".section .text._start, \"ax\"",
    ".global _start",
    "_start:",
    "xor ebp, ebp",      // terminate frame-pointer chains
    "mov rdi, rsp",      // pass the initial stack (argc, argv...) to Rust
    "and rsp, -16",
    "call {start}",
    "ud2",
    start = sym rust_start,
);

unsafe extern "C" {
    fn __plane9_main() -> i32; // provided by the user's entry! macro
}

extern "C" fn rust_start(sp: *const u64) -> ! {
    unsafe { crate::env::init(sp) };
    let code = unsafe { __plane9_main() };
    crate::sys::exit(code)
}

pub trait Termination {
    fn report(self) -> i32;
}
impl Termination for () {
    fn report(self) -> i32 {
        0
    }
}
impl<E: core::fmt::Debug> Termination for Result<(), E> {
    fn report(self) -> i32 {
        match self {
            Ok(()) => 0,
            Err(e) => {
                crate::eprintln!("error: {e:?}");
                1
            }
        }
    }
}

#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn __plane9_main() -> i32 {
            $crate::rt::Termination::report($main())
        }
    };
}

#[cfg(feature = "panic_handler")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    use core::sync::atomic::{AtomicBool, Ordering};
    static PANICKING: AtomicBool = AtomicBool::new(false);
    // Guard against a panic while printing a panic.
    if !PANICKING.swap(true, Ordering::SeqCst) {
        let _ =
            core::fmt::Write::write_fmt(&mut crate::io::Stderr, format_args!("panic: {info}\n"));
    }
    crate::sys::exit(101)
}
