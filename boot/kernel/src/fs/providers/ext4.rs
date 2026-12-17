use alloc::sync::Arc;
use block::BlockDevice;
use fsp::{FileSystemError, Result};

use crate::fs::providers::dev::find_disk;

pub struct KernelDisks;

impl ext4::DeviceSource for KernelDisks {
    fn open(args: &str) -> Result<Arc<dyn BlockDevice>> {
        find_disk(args).ok_or(FileSystemError::NotFound)
    }

    fn now() -> u64 {
        time::stamp().unix_secs()
    }
}

pub type Ext4Provider = ext4::Ext4Fs<KernelDisks>;
