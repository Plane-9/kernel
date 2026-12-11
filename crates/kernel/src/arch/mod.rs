// SPDX-License-Identifier: MPL-2.0

//! x86_64 CPU setup: segmentation and interrupts.

pub mod gdt;
pub mod interrupts;
pub mod syscall;
pub mod usermode;
