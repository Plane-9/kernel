// SPDX-License-Identifier: MPL-2.0

#![no_std]
#![cfg_attr(not(test), no_main)]
#![feature(abi_x86_interrupt, allocator_ext)]

extern crate alloc;

#[macro_use]
mod log;

mod arch;
mod boot;
mod cons;
mod drivers;
mod exec;
mod fs;
mod input;
mod params;
mod power;
mod rng;
mod syscall;
mod task;

pub use boot::*;
