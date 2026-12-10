//! The Device Provider
//! Attached to /dev

mod registry;

use alloc::{string::ToString, sync::Arc, vec::Vec};
use plane9_fs::{AttachSpec, Path};

use crate::fs::{
    self, DirEntry,
    FileSystemError::{self, Unsupported},
    FileSystemProvider, Metadata, NodeData, NodeId, NodeKind, Permissions, Result,
};

const ROOT: NodeId = NodeId(0);

/// The device behind `node`; the root is a directory, not a device.
fn device(node: NodeId) -> Result<Arc<dyn Device>> {
    if node == ROOT {
        return Err(FileSystemError::IsADirectory);
    }
    registry::get_device_by_id(node).ok_or(FileSystemError::Stale)
}

pub trait Device: Send + Sync {
    fn read(&self, _offset: u64, _buf: &mut [u8]) -> Result<usize> {
        Err(Unsupported)
    }
    fn write(&self, _offset: u64, _buf: &[u8]) -> Result<usize> {
        Err(Unsupported)
    }
    fn size(&self) -> Option<u64> {
        None
    }
    fn perms(&self) -> Permissions {
        Permissions::from_octal(0o666)
    }
}

pub struct DeviceProvider {}

impl FileSystemProvider for DeviceProvider {
    fn attach(_args: &str) -> Result<Self>
    where
        Self: Sized,
    {
        Ok(Self {})
    }

    fn root(&self) -> Result<NodeId> {
        Ok(ROOT)
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        if node != ROOT {
            device(node)?;
            return Err(FileSystemError::NotADirectory);
        }
        registry::get_device_node_id(name).ok_or(FileSystemError::NotFound)
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let (kind, perms) = if node == ROOT {
            (NodeData::Directory, Permissions::from_octal(0o755))
        } else {
            let dev = device(node)?;
            (NodeData::File { size: dev.size() }, dev.perms())
        };
        Ok(Metadata {
            kind,
            perms,
            modified: None,
            generation: 0,
        })
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        device(node)?.read(offset, buf)
    }

    /// The cursor is the next device id, so registering devices meanwhile never skips one.
    fn read_dir(&self, node: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        if node != ROOT {
            device(node)?;
            return Err(FileSystemError::NotADirectory);
        }
        registry::with_registry(|registry| {
            out.extend(
                registry
                    .entries_from(NodeId(cursor))
                    .map(|(node, name)| DirEntry {
                        name: name.to_string(),
                        node,
                        kind: NodeKind::File,
                    }),
            );
        });
        Ok(None)
    }

    fn write(&self, node: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        device(node)?.write(offset, buf)
    }
}

pub fn init() -> Result<()> {
    registry::register_default_devices()?;

    fs::create(
        &Path::new("/dev")?,
        NodeData::Attachment(AttachSpec {
            provider: "dev".to_string(),
            args: "".to_string(),
        }),
        0o755,
    )?;

    Ok(())
}
