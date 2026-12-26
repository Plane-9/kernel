use alloc::{
    collections::BTreeMap,
    format,
    string::String,
    sync::{Arc, Weak},
    vec::Vec,
};
use core::marker::PhantomData;

use block::BlockDevice;
use fsp::{
    AttachSpec, Attaching, DirEntry as FsDirEntry, FileSystemError, FileSystemProvider, Metadata,
    NodeData, NodeId, NodeKind, Owner, Permissions, Result, StatChanges,
};
use spin::Mutex;

use crate::{Attr, Ext4, FileKind, Inode, NewNode, ROOT_INODE};

/// What the kernel supplies: the device named by the attach arguments, and the time.
pub trait DeviceSource {
    fn open(args: &str) -> Result<Arc<dyn BlockDevice>>;
    /// The current time, in Unix seconds.
    fn now() -> u64;
}

/// Attachments are stored as symlinks to `//:provider/:args`, the attach syntax.
const ATTACH_PREFIX: &str = "//:";
const ARGS_SEPARATOR: &str = "/:";

/// Every mounted filesystem, by device: instances on one device share it.
static MOUNTS: Mutex<Vec<(usize, Weak<Ext4>)>> = Mutex::new(Vec::new());

fn mount_shared(dev: Arc<dyn BlockDevice>, clock: fn() -> u64) -> Result<Arc<Ext4>> {
    let key = Arc::as_ptr(&dev) as *const () as usize;
    let mut mounts = MOUNTS.lock();
    mounts.retain(|(_, fs)| fs.strong_count() > 0);
    if let Some(fs) = mounts
        .iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, fs)| fs.upgrade())
    {
        return Ok(fs);
    }
    let fs = Arc::new(Ext4::mount(dev, clock)?);
    mounts.push((key, Arc::downgrade(&fs)));
    Ok(fs)
}

fn encode_spec(spec: &AttachSpec) -> Result<String> {
    if spec.provider.is_empty() || spec.provider.contains('/') {
        return Err(FileSystemError::InvalidArgument);
    }
    Ok(match spec.args.is_empty() {
        true => format!("{ATTACH_PREFIX}{}", spec.provider),
        false => format!(
            "{ATTACH_PREFIX}{}{ARGS_SEPARATOR}{}",
            spec.provider, spec.args
        ),
    })
}

fn decode_spec(target: &str) -> Option<AttachSpec> {
    let rest = target.strip_prefix(ATTACH_PREFIX)?;
    let (provider, args) = rest.split_once(ARGS_SEPARATOR).unwrap_or((rest, ""));
    Some(AttachSpec {
        provider: provider.into(),
        args: args.into(),
    })
}

pub struct Ext4Fs<S> {
    fs: Arc<Ext4>,
    /// The directory each node was last reached from, so `set_stat` can rename it.
    parents: Mutex<BTreeMap<u32, u32>>,
    source: PhantomData<fn() -> S>,
}

/// The generation makes an id stale once its inode is freed and reused.
fn id(inode: &Inode) -> NodeId {
    NodeId(inode.ino as u64 | (inode.generation() as u64) << 32)
}

fn node_kind(kind: FileKind) -> Option<NodeKind> {
    match kind {
        FileKind::Regular => Some(NodeKind::File),
        FileKind::Directory => Some(NodeKind::Directory),
        FileKind::Symlink => Some(NodeKind::Symlink),
        FileKind::Other => None,
    }
}

impl<S: DeviceSource> Ext4Fs<S> {
    pub fn new(dev: Arc<dyn BlockDevice>) -> Result<Self> {
        Ok(Self {
            fs: mount_shared(dev, S::now)?,
            parents: Mutex::new(BTreeMap::new()),
            source: PhantomData,
        })
    }

    pub fn fs(&self) -> &Ext4 {
        &self.fs
    }

    fn inode(&self, node: NodeId) -> Result<Inode> {
        let ino = node.0 as u32;
        let inode = self.fs.read_inode(ino)?;
        if inode.generation() != (node.0 >> 32) as u32 {
            return Err(FileSystemError::Stale);
        }
        self.fs.check_live(&inode)?;
        Ok(inode)
    }

    /// A symlink's data: an attachment when its target uses the attach syntax.
    fn link_data(&self, inode: &Inode) -> Result<NodeData> {
        let target = String::from_utf8(self.fs.read_link(inode)?)
            .map_err(|_| FileSystemError::InvalidData)?;
        Ok(match decode_spec(&target) {
            Some(spec) => NodeData::Attachment(spec),
            None => NodeData::Symlink { target },
        })
    }

    fn child(&self, dir: &Inode, ino: u32) -> Result<Inode> {
        let inode = self.fs.read_inode(ino)?;
        self.parents.lock().insert(ino, dir.ino);
        Ok(inode)
    }

    fn name_in(&self, dir: &Inode, ino: u32) -> Result<String> {
        self.fs
            .read_dir(dir)?
            .into_iter()
            .find(|e| e.inode == ino && e.name != b"." && e.name != b"..")
            .and_then(|e| String::from_utf8(e.name).ok())
            .ok_or(FileSystemError::NotFound)
    }
}

impl<S> Ext4Fs<S> {
    /// Unmounts once no other instance shares the filesystem.
    fn release(&self) -> Result<()> {
        if Arc::strong_count(&self.fs) == 1 {
            self.fs.unmount()?;
        }
        Ok(())
    }
}

impl<S> Drop for Ext4Fs<S> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

impl<S: DeviceSource> FileSystemProvider for Ext4Fs<S> {
    fn attach<A: Attaching>(args: &str, _: A) -> Result<Self> {
        Self::new(S::open(args)?)
    }

    fn root(&self) -> Result<NodeId> {
        Ok(id(&self.fs.read_inode(ROOT_INODE)?))
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        let dir = self.inode(node)?;
        let ino = self
            .fs
            .lookup(&dir, name.as_bytes())?
            .ok_or(FileSystemError::NotFound)?;
        Ok(id(&self.child(&dir, ino)?))
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let inode = self.inode(node)?;
        let kind = match inode.kind() {
            FileKind::Regular => NodeData::File {
                size: Some(inode.size()),
            },
            FileKind::Directory => NodeData::Directory,
            FileKind::Symlink => self.link_data(&inode)?,
            FileKind::Other => return Err(FileSystemError::Unsupported),
        };
        Ok(Metadata {
            kind,
            perms: Permissions::from_octal(inode.mode() & 0o777),
            owner: Owner {
                uid: inode.uid(),
                gid: inode.gid(),
            },
            modified: Some(inode.mtime() as u64),
            generation: inode.version(),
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
        _cursor: u64,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<Option<u64>> {
        let dir = self.inode(node)?;
        for entry in self.fs.read_dir(&dir)? {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            // Names that aren't UTF-8 can't be represented, so skip them.
            let Ok(name) = String::from_utf8(entry.name) else {
                continue;
            };
            let inode = self.child(&dir, entry.inode)?;
            let kind = match inode.kind() {
                FileKind::Symlink => self.link_data(&inode)?.kind(),
                other => match node_kind(other) {
                    Some(kind) => kind,
                    None => continue,
                },
            };
            out.push(FsDirEntry {
                name,
                node: id(&inode),
                kind,
            });
        }
        Ok(None) // everything is returned in one call
    }

    fn write(&self, node: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        let inode = self.inode(node)?;
        Ok(self.fs.write(inode.ino, offset, buf)?)
    }

    fn create(
        &self,
        parent: NodeId,
        name: &str,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    ) -> Result<NodeId> {
        let dir = self.inode(parent)?;
        let spec = match &data {
            NodeData::Attachment(spec) => encode_spec(spec)?,
            _ => String::new(),
        };
        let node = match &data {
            NodeData::File { .. } => NewNode::File,
            NodeData::Directory => NewNode::Directory,
            NodeData::Symlink { target } if target.starts_with(ATTACH_PREFIX) => {
                return Err(FileSystemError::InvalidArgument);
            }
            NodeData::Symlink { target } => NewNode::Symlink(target.as_bytes()),
            NodeData::Attachment(_) => NewNode::Symlink(spec.as_bytes()),
        };
        let ino = self
            .fs
            .create(dir.ino, name.as_bytes(), node, perms.to_bits(), owner)?;
        Ok(id(&self.child(&dir, ino)?))
    }

    fn remove(&self, parent: NodeId, name: &str) -> Result<()> {
        let dir = self.inode(parent)?;
        Ok(self.fs.unlink(dir.ino, name.as_bytes())?)
    }

    fn set_stat(&self, node: NodeId, changes: &StatChanges) -> Result<()> {
        let inode = self.inode(node)?;
        let attr = Attr {
            perm: changes.perms.map(|p| p.to_bits()),
            uid: changes.uid,
            gid: changes.gid,
            mtime: changes.modified,
            size: changes.size,
        };
        if attr != Attr::default() {
            self.fs.set_attr(inode.ino, &attr)?;
        }

        if let Some(new_name) = &changes.name {
            if inode.ino == ROOT_INODE {
                return Err(FileSystemError::InvalidPath);
            }
            let parent = match inode.kind() {
                FileKind::Directory => self.fs.lookup(&inode, b"..")?,
                _ => self.parents.lock().get(&inode.ino).copied(),
            }
            .ok_or(FileSystemError::NotFound)?;
            let dir = self.fs.read_inode(parent)?;
            let old_name = self.name_in(&dir, inode.ino)?;
            self.fs
                .rename(parent, old_name.as_bytes(), parent, new_name.as_bytes())?;
        }
        Ok(())
    }

    fn rename(
        &self,
        old_parent: NodeId,
        old_name: &str,
        new_parent: NodeId,
        new_name: &str,
    ) -> Result<()> {
        let old_dir = self.inode(old_parent)?;
        let new_dir = self.inode(new_parent)?;
        self.fs.rename(
            old_dir.ino,
            old_name.as_bytes(),
            new_dir.ino,
            new_name.as_bytes(),
        )?;
        if let Some(ino) = self
            .fs
            .lookup(&self.fs.read_inode(new_dir.ino)?, new_name.as_bytes())?
        {
            self.parents.lock().insert(ino, new_dir.ino);
        }
        Ok(())
    }

    fn open(&self, node: NodeId, _flags: u32) -> Result<NodeId> {
        self.fs.open(self.inode(node)?.ino)?;
        Ok(node)
    }

    fn close(&self, node: NodeId) -> Result<()> {
        Ok(self.fs.close(node.0 as u32)?)
    }

    fn detach(&self) -> Result<()> {
        self.release()
    }
}
