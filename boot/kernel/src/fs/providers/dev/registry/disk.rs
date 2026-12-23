use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};
use block::{BlockDevice, read_mbr};
use fsp::{FileSystemError, Permissions, Result};
use spin::RwLock;

use crate::fs::providers::dev::{
    prot::{Control, ControlRequest, DataCtrlProtocol},
    scheme::DeviceIndexingScheme,
};

static DISKS: RwLock<DeviceIndexingScheme<Arc<dyn BlockDevice>>> =
    RwLock::new(DeviceIndexingScheme::new());

pub fn disks() -> Vec<(String, Arc<dyn BlockDevice>)> {
    DISKS
        .read()
        .entries()
        .map(|(name, disk)| (name.to_string(), disk))
        .collect()
}

/// Accepts "blk0p1" or "/dev/blk0p1".
pub fn find_disk(name: &str) -> Option<Arc<dyn BlockDevice>> {
    let name = name.strip_prefix("/dev/").unwrap_or(name);
    DISKS.read().get(name)
}

struct Storage {
    disk: Arc<dyn BlockDevice>,
    write_lock: Arc<spin::Mutex<()>>,
}

impl Storage {
    fn size_bytes(&self) -> u64 {
        self.disk.block_count() * self.disk.block_size() as u64
    }

    fn clamp(&self, offset: u64, len: usize) -> usize {
        self.size_bytes().saturating_sub(offset).min(len as u64) as usize
    }
}

impl DataCtrlProtocol for Storage {
    fn data_permisions(&self) -> Permissions {
        Permissions::from_octal(if self.disk.read_only() { 0o400 } else { 0o600 })
    }

    fn data_size(&self) -> u64 {
        self.size_bytes()
    }

    fn ctrl_read(&self) -> Control {
        let mut info = Control::new();
        info.add("blocks", Some(&self.disk.block_count().to_string()));
        info.add("blocksize", Some(&self.disk.block_size().to_string()));
        info
    }

    fn ctrl_write(&self, _requests: Vec<ControlRequest>) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }

    fn data_read(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let block = self.disk.block_size();
        let len = self.clamp(offset, buf.len());
        let mut bounce = vec![0; block];
        let mut done = 0;
        while done < len {
            let pos = offset + done as u64;
            let (first, skip) = (pos / block as u64, (pos % block as u64) as usize);
            let left = len - done;

            done += if skip == 0 && left >= block {
                let n = left - left % block;
                self.disk.read_blocks(first, &mut buf[done..done + n])?;
                n
            } else {
                let n = left.min(block - skip);
                self.disk.read_blocks(first, &mut bounce[..])?;
                buf[done..done + n].copy_from_slice(&bounce[skip..skip + n]);
                n
            };
        }
        Ok(len)
    }

    fn data_write(&self, offset: u64, buf: &[u8]) -> Result<usize> {
        if self.disk.read_only() {
            return Err(FileSystemError::Unsupported);
        }
        let block = self.disk.block_size();
        let len = self.clamp(offset, buf.len());
        let mut bounce = vec![0; block];
        let _guard = self.write_lock.lock();

        let mut done = 0;
        while done < len {
            let pos = offset + done as u64;
            let (first, skip) = (pos / block as u64, (pos % block as u64) as usize);
            let left = len - done;

            done += if skip == 0 && left >= block {
                let n = left - left % block;
                self.disk.write_blocks(first, &buf[done..done + n])?;
                n
            } else {
                let n = left.min(block - skip);
                self.disk.read_blocks(first, &mut bounce)?;
                bounce[skip..skip + n].copy_from_slice(&buf[done..done + n]);
                self.disk.write_blocks(first, &bounce)?;
                n
            };
        }
        Ok(len)
    }
}

pub fn register_disk(prefix: &str, disk: Arc<dyn BlockDevice>) -> Result<String> {
    if disk.block_size() < 512 {
        return Err(FileSystemError::InvalidArgument);
    }
    let write_lock = Arc::new(spin::Mutex::new(()));
    let storage = |disk: Arc<dyn BlockDevice>| {
        Arc::new(Storage {
            disk,
            write_lock: write_lock.clone(),
        })
    };

    let name = DISKS
        .write()
        .register(prefix, "", disk.clone(), storage(disk.clone()))?;
    for (number, partition) in read_mbr(&disk)? {
        let partition: Arc<dyn BlockDevice> = Arc::new(partition);
        DISKS.write().register_unindexed(
            &format!("{name}p{number}"),
            partition.clone(),
            storage(partition),
        )?;
    }
    Ok(name)
}
