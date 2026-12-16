#![no_std]
extern crate alloc;

mod bytes;
mod error;
mod extent;
mod features;
mod fs;
mod group_desc;
mod inode;
mod superblock;

pub use error::{Ext4Error, Result};
pub use fs::{Ext4, ROOT_INODE};
pub use inode::{EXTENTS_FL, FileKind, INLINE_DATA_FL, Inode};
pub use superblock::Superblock;
