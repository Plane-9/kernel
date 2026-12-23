//! The Device Provider
//! Attached to /dev

mod node;
pub mod prot;
mod registry;
pub mod scheme;

pub use registry::disk::{disks, find_disk, register_disk};
pub use registry::net::{NetworkInterface, NetworkStats, find_net, nets, register_net};

use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use fsp::{AttachSpec, Attaching, NodeId, NodeKind, Owner, POLL_IN, POLL_OUT};
use vfs::Path;

use self::node::DevNode;
use crate::fs::{
    self, DirEntry,
    FileSystemError::{self, Unsupported},
    FileSystemProvider, Metadata, NodeData, Permissions, Result,
};

/// A device is either a single file or a flat directory of files.
///
/// In the I/O methods, `file` is the index into [`Device::files`].
/// It is always 0 for single-file devices.
pub trait Device: Send + Sync {
    /// `None` for a single file, or the names of the files in the directory.
    /// The list is fixed, as node ids encode positions in it.
    fn files(&self) -> Option<&'static [&'static str]> {
        None
    }
    fn read(&self, _file: usize, _offset: u64, _buf: &mut [u8]) -> Result<usize> {
        Err(Unsupported)
    }
    fn write(&self, _file: usize, _offset: u64, _buf: &[u8]) -> Result<usize> {
        Err(Unsupported)
    }
    fn size(&self, _file: usize) -> Option<u64> {
        None
    }
    /// Which of `POLL_IN` and `POLL_OUT` would not block.
    fn poll(&self, _file: usize) -> u32 {
        POLL_IN | POLL_OUT
    }
    fn perms(&self, _file: usize) -> Permissions {
        Permissions::from_octal(0o666)
    }
}

fn device(id: u32) -> Result<Arc<dyn Device>> {
    registry::get_device_by_id(id).ok_or(FileSystemError::Stale)
}

/// The device and file index to do I/O on. Fails for directories.
fn file(node: NodeId) -> Result<(Arc<dyn Device>, usize)> {
    match DevNode::decode(node) {
        DevNode::Root => Err(FileSystemError::IsADirectory),
        DevNode::Device(id) => {
            let dev = device(id)?;
            if dev.files().is_some() {
                return Err(FileSystemError::IsADirectory);
            }
            Ok((dev, 0))
        }
        DevNode::File(id, index) => {
            let dev = device(id)?;
            let index = index as usize;
            if dev.files().is_none_or(|files| index >= files.len()) {
                return Err(FileSystemError::Stale);
            }
            Ok((dev, index))
        }
    }
}

pub struct DevProvider;

impl FileSystemProvider for DevProvider {
    fn attach<A: Attaching>(_args: &str, _: A) -> Result<Self>
    where
        Self: Sized,
    {
        Ok(Self)
    }

    fn root(&self) -> Result<NodeId> {
        Ok(DevNode::Root.encode())
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        match DevNode::decode(node) {
            DevNode::Root => registry::get_device_id(name)
                .map(|id| DevNode::Device(id).encode())
                .ok_or(FileSystemError::NotFound),
            DevNode::Device(id) => {
                let files = device(id)?.files().ok_or(FileSystemError::NotADirectory)?;
                let index = files
                    .iter()
                    .position(|&file| file == name)
                    .ok_or(FileSystemError::NotFound)?;
                Ok(DevNode::File(id, index as u32).encode())
            }
            DevNode::File(..) => {
                file(node)?;
                Err(FileSystemError::NotADirectory)
            }
        }
    }

    fn poll(&self, node: NodeId) -> Result<u32> {
        match DevNode::decode(node) {
            DevNode::Root => Ok(POLL_IN),
            _ => match file(node) {
                Ok((dev, index)) => Ok(dev.poll(index)),
                Err(FileSystemError::IsADirectory) => Ok(POLL_IN),
                Err(err) => Err(err),
            },
        }
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let is_dir = match DevNode::decode(node) {
            DevNode::Root => true,
            DevNode::Device(id) => device(id)?.files().is_some(),
            DevNode::File(..) => false,
        };
        let (kind, perms) = if is_dir {
            (NodeData::Directory, Permissions::from_octal(0o755))
        } else {
            let (dev, index) = file(node)?;
            (
                NodeData::File {
                    size: dev.size(index),
                },
                dev.perms(index),
            )
        };
        Ok(Metadata {
            kind,
            perms,
            owner: Owner::default(),
            modified: None,
            generation: 0,
        })
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let (dev, index) = file(node)?;
        dev.read(index, offset, buf)
    }

    /// The cursor is the next device id, so registering devices meanwhile never skips one.
    fn read_dir(&self, node: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        match DevNode::decode(node) {
            DevNode::Root => {
                // A cursor past the last possible id has nothing left to list.
                let Ok(from) = u32::try_from(cursor) else {
                    return Ok(None);
                };
                registry::with_registry(|registry| {
                    out.extend(registry.entries_from(from).map(|(id, name, dev)| DirEntry {
                        name: name.to_string(),
                        node: DevNode::Device(id).encode(),
                        kind: if dev.files().is_some() {
                            NodeKind::Directory
                        } else {
                            NodeKind::File
                        },
                    }));
                });
            }
            DevNode::Device(id) => {
                let files = device(id)?.files().ok_or(FileSystemError::NotADirectory)?;
                out.extend(
                    files
                        .iter()
                        .enumerate()
                        .skip(cursor as usize)
                        .map(|(index, name)| DirEntry {
                            name: name.to_string(),
                            node: DevNode::File(id, index as u32).encode(),
                            kind: NodeKind::File,
                        }),
                );
            }
            DevNode::File(..) => {
                file(node)?;
                return Err(FileSystemError::NotADirectory);
            }
        }
        Ok(None)
    }

    fn write(&self, node: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        let (dev, index) = file(node)?;
        dev.write(index, offset, buf)
    }
}

pub fn init() -> Result<()> {
    registry::register_default_devices()?;

    fs::attach(
        &Path::root().join("dev"),
        AttachSpec {
            provider: String::from("dev"),
            args: String::new(),
        },
    )?;
    Ok(())
}
