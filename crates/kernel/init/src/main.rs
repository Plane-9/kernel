// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![no_main]

use bootloader_api::{BootInfo, BootloaderConfig, config::Mapping, entry_point};

const CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    // Keeps the lower half free for user address spaces.
    config.mappings.dynamic_range_start = Some(0xffff_8000_0000_0000);

    config
};

entry_point!(kernel_main, config = &CONFIG);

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
