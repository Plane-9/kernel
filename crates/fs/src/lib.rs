// SPDX-License-Identifier: MPL-2.0

//! Plane9's filesystem layer

#![no_std]

extern crate alloc;

mod contract;
pub mod providers;
mod vfs;

pub use contract::*;
pub use vfs::{Constructor, InstanceId, MAX_REDIRECTS, Node, Vfs, VfsBuilder};
