// SPDX-License-Identifier: MPL-2.0

//! x86_64 CPU setup: segmentation and interrupts.

pub mod gdt;
pub mod interrupts;
pub mod syscall;
pub mod usermode;

pub fn enable_page_protections() {
    const EXTENDED_FEATURES: u32 = 0x8000_0001;
    const NX_FEATURE: u32 = 1 << 20;

    let max_extended_leaf = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    assert!(
        max_extended_leaf >= EXTENDED_FEATURES,
        "CPU does not report extended feature flags"
    );
    let features = core::arch::x86_64::__cpuid(EXTENDED_FEATURES);
    assert!(features.edx & NX_FEATURE != 0, "CPU does not support NX");

    use x86_64::registers::{
        control::{Cr0, Cr0Flags},
        model_specific::{Efer, EferFlags},
    };

    if !Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE) {
        unsafe {
            Efer::write(Efer::read() | EferFlags::NO_EXECUTE_ENABLE);
        }
    }
    if !Cr0::read().contains(Cr0Flags::WRITE_PROTECT) {
        unsafe {
            Cr0::write(Cr0::read() | Cr0Flags::WRITE_PROTECT);
        }
    }

    assert!(Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE));
    assert!(Cr0::read().contains(Cr0Flags::WRITE_PROTECT));
    crate::serial_println!("page protections: EFER.NXE=1 CR0.WP=1");
}
