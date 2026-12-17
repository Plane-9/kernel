#![cfg_attr(not(test), no_std)]
extern crate alloc;

mod allocate;
mod bytes;
mod csum;
mod dir;
mod error;
mod extent;
mod features;
mod fs;
mod group;
mod inode;
mod journal;
mod ops;
mod provider;
mod superblock;
mod transaction;

#[cfg(test)]
mod tests;

pub use dir::DirEntry;
pub use error::{Ext4Error, Result};
pub use fs::Ext4;
pub use inode::{EXTENTS_FL, FileKind, INLINE_DATA_FL, Inode, ROOT_INODE};
pub use ops::{Attr, NewNode};
pub use provider::{DeviceSource, Ext4Fs};
pub use superblock::Superblock;
