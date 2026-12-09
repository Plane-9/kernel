// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![no_main]

use bootloader_api::{BootInfo, entry_point};

entry_point!(kernel_main);

// This is the entrypoint for the kernel.
fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    // Call the main function of the kernel crate
    kernel::main(boot_info);

    // Enter an infinite loop to prevent the kernel from exiting
    kernel::halt_loop();
}

/// This function is called on panic.
#[panic_handler]
#[cfg(not(test))]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Call the panic handler of the kernel crate
    kernel::panic_handler(info);
}
