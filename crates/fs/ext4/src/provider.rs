use alloc::{string::String, sync::Arc, vec::Vec};
use core::marker::PhantomData;

use block::BlockDevice;
use fsp::{
    DirEntry as FsDirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId,
    NodeKind, Permissions, Result,
};

use crate::{Ext4, FileKind, Inode, ROOT_INODE};

/// Turns attach arguments into a device. Implemented by the kernel.
pub trait DeviceSource {
    fn open(args: &str) -> Result<Arc<dyn BlockDevice>>;
}

pub struct Ext4Fs<S> {
    fs: Ext4,
    source: PhantomData<fn() -> S>,
}

impl<S> Ext4Fs<S> {
    pub fn new(dev: Arc<dyn BlockDevice>) -> Result<Self> {
        Ok(Self {
            fs: Ext4::mount(dev)?,
            source: PhantomData,
        })
    }

    fn inode(&self, node: NodeId) -> Result<Inode> {
        let ino = u32::try_from(node.0).map_err(|_| FileSystemError::Stale)?;
        let inode = self.fs.read_inode(ino)?;
        if inode.links == 0 {
            return Err(FileSystemError::Stale);
        }
        Ok(inode)
    }
}

fn node_kind(kind: FileKind) -> Option<NodeKind> {
    match kind {
        FileKind::Regular => Some(NodeKind::File),
        FileKind::Directory => Some(NodeKind::Directory),
        FileKind::Symlink => Some(NodeKind::Symlink),
        FileKind::Other => None,
    }
}

impl<S: DeviceSource> FileSystemProvider for Ext4Fs<S> {
    fn attach(args: &str) -> Result<Self> {
        Self::new(S::open(args)?)
    }

    fn root(&self) -> Result<NodeId> {
        Ok(NodeId(ROOT_INODE as u64))
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        let dir = self.inode(node)?;
        self.fs
            .read_dir(&dir)?
            .into_iter()
            .find(|e| e.name == name.as_bytes())
            .map(|e| NodeId(e.inode as u64))
            .ok_or(FileSystemError::NotFound)
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let inode = self.inode(node)?;
        let kind = match inode.kind() {
            FileKind::Regular => NodeData::File {
                size: Some(inode.size),
            },
            FileKind::Directory => NodeData::Directory,
            FileKind::Symlink => NodeData::Symlink {
                target: String::from_utf8(self.fs.read_link(&inode)?)
                    .map_err(|_| FileSystemError::InvalidData)?,
            },
            FileKind::Other => return Err(FileSystemError::Unsupported),
        };
        Ok(Metadata {
            kind,
            perms: Permissions::from_octal(inode.mode & 0o777),
            modified: Some(inode.mtime as u64),
            generation: 0, // nothing changes on a read-only mount
        })
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let inode = self.inode(node)?;
        match inode.kind() {
            FileKind::Regular => Ok(self.fs.read_at(&inode, offset, buf)?),
            FileKind::Directory => Err(FileSystemError::IsADirectory),
            _ => Err(FileSystemError::InvalidArgument),
        }
    }

    fn read_dir(
        &self,
        node: NodeId,
        cursor: u64,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<Option<u64>> {
        let dir = self.inode(node)?;
        let skip = usize::try_from(cursor).unwrap_or(usize::MAX);
        for entry in self.fs.read_dir(&dir)?.into_iter().skip(skip) {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            // Names that aren't UTF-8 can't be represented, so skip them.
            let Ok(name) = String::from_utf8(entry.name) else {
                continue;
            };
            let node = NodeId(entry.inode as u64);
            let Some(kind) = node_kind(self.inode(node)?.kind()) else {
                continue;
            };
            out.push(FsDirEntry { name, node, kind });
        }
        Ok(None) // everything is returned in one call
    }
}
