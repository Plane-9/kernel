// SPDX-License-Identifier: MPL-2.0

//! Plane9's filesystem layer

#![no_std]

extern crate alloc;

pub mod block;
mod contract;
mod ns;
mod path;
pub mod providers;
mod vfs;

pub use contract::*;
pub use ns::{Namespace, NsOrdering, NsSource, Rule, RuleSource};
pub use path::Path;
pub use vfs::{Constructor, InstanceId, Located, MAX_REDIRECTS, Node, Vfs, VfsBuilder};
