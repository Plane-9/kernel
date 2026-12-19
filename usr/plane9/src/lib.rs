#![no_std]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "alloc")]
pub mod allocation;

mod raw;

pub mod env;
pub mod error;
pub mod fs;
pub mod io;
pub mod note;
pub mod path;
pub mod rt;
#[cfg(feature = "alloc")]
pub mod srv;
pub mod sync;
pub mod sys;
#[cfg(feature = "alloc")]
pub mod thread;
mod tls;
