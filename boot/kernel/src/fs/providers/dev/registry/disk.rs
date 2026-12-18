use alloc::{collections::BTreeMap, format, string::String, sync::Arc, vec, vec::Vec};
use block::{BlockDevice, read_mbr};
use fsp::{FileSystemError, Permissions, Result};

use crate::fs::providers::dev::Device;

const FILES: &[&str] = &["data", "ctrl"];
const DATA: usize = 0;
const CTRL: usize = 1;

static NEXT: spin::Mutex<BTreeMap<&'static str, u32>> = spin::Mutex::new(BTreeMap::new());
static DISKS: spin::Mutex<BTreeMap<String, Arc<dyn BlockDevice>>> =
    spin::Mutex::new(BTreeMap::new());

pub fn disks() -> Vec<(String, Arc<dyn BlockDevice>)> {
    DISKS
        .lock()
        .iter()
        .map(|(name, disk)| (name.clone(), disk.clone()))
        .collect()
}

/// Accepts "blk0p1" or "/dev/blk0p1".
pub fn find_disk(name: &str) -> Option<Arc<dyn BlockDevice>> {
    let name = name.strip_prefix("/dev/").unwrap_or(name);
    DISKS.lock().get(name).cloned()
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

impl Device for Storage {
    fn files(&self) -> Option<&'static [&'static str]> {
        Some(FILES)
    }

    fn size(&self, file: usize) -> Option<u64> {
        (file == DATA).then(|| self.size_bytes())
    }

    fn perms(&self, file: usize) -> Permissions {
        Permissions::from_octal(match file {
            DATA if self.disk.read_only() => 0o400,
            DATA => 0o600,
            _ => 0o444,
        })
    }

    fn read(&self, file: usize, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let block = self.disk.block_size();

        if file == CTRL {
            let info: String = format!(
                "blocks {}\nblocksize {}\n",
                self.disk.block_count(),
                self.disk.block_size()
            );
            let rest = info.as_bytes().get(offset as usize..).unwrap_or(&[]);
            let n = rest.len().min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            return Ok(n);
        }

        let len = self.clamp(offset, buf.len());
        let mut bounce = vec![0; len];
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

    fn write(&self, file: usize, offset: u64, buf: &[u8]) -> Result<usize> {
        if file != DATA || self.disk.read_only() {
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

pub fn register_disk(prefix: &'static str, disk: Arc<dyn BlockDevice>) -> Result<String> {
    if disk.block_size() < 512 {
        return Err(FileSystemError::InvalidArgument);
    }
    let index = {
        let mut next = NEXT.lock();
        let slot = next.entry(prefix).or_insert(0);
        let index = *slot;
        *slot += 1;
        index
    };
    let name = format!("{prefix}{index}");
    let write_lock = Arc::new(spin::Mutex::new(()));

    let add = |name: &str, disk: Arc<dyn BlockDevice>| -> Result<()> {
        let write_lock = write_lock.clone();
        let storage = Storage {
            disk: disk.clone(),
            write_lock,
        };
        super::register(name, Arc::new(storage))?;
        DISKS.lock().insert(String::from(name), disk);
        Ok(())
    };

    add(&name, disk.clone())?;
    for (number, partition) in read_mbr(&disk)? {
        add(&format!("{name}p{number}"), Arc::new(partition))?;
    }
    Ok(name)
}
