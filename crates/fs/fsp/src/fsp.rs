use alloc::{string::String, sync::Arc, vec::Vec};

use crate::{FileSystemError, Result};

/// What an attachment node points to: a provider type (a key in the VFS registry)
/// and the arguments its constructor receives.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AttachSpec {
    pub provider: String,
    pub args: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    File,
    Directory,
    Symlink,
    Attachment,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeData {
    File { size: Option<u64> },
    Directory,
    Symlink { target: String },
    Attachment(AttachSpec),
}

impl NodeData {
    /// The tag of this node, without its data.
    pub fn kind(&self) -> NodeKind {
        match self {
            NodeData::File { .. } => NodeKind::File,
            NodeData::Directory => NodeKind::Directory,
            NodeData::Symlink { .. } => NodeKind::Symlink,
            NodeData::Attachment(_) => NodeKind::Attachment,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PermissionsBits {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl PermissionsBits {
    pub const fn new(read: bool, write: bool, execute: bool) -> Self {
        Self {
            read,
            write,
            execute,
        }
    }

    pub const fn read_only() -> Self {
        Self::new(true, false, false)
    }

    pub const fn read_write() -> Self {
        Self::new(true, true, false)
    }

    pub const fn all() -> Self {
        Self::new(true, true, true)
    }

    pub fn to_bits(&self) -> u8 {
        let mut bits = 0;
        if self.read {
            bits |= 0b100;
        }
        if self.write {
            bits |= 0b010;
        }
        if self.execute {
            bits |= 0b001;
        }
        bits
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Permissions {
    pub owner: PermissionsBits,
    pub group: PermissionsBits,
    pub other: PermissionsBits,
}

impl Permissions {
    pub fn from_octal(octal: u16) -> Self {
        let owner = PermissionsBits::new(
            (octal & 0o400) != 0,
            (octal & 0o200) != 0,
            (octal & 0o100) != 0,
        );
        let group = PermissionsBits::new(
            (octal & 0o040) != 0,
            (octal & 0o020) != 0,
            (octal & 0o010) != 0,
        );
        let other = PermissionsBits::new(
            (octal & 0o004) != 0,
            (octal & 0o002) != 0,
            (octal & 0o001) != 0,
        );
        Self {
            owner,
            group,
            other,
        }
    }

    pub const fn new(
        owner: PermissionsBits,
        group: PermissionsBits,
        other: PermissionsBits,
    ) -> Self {
        Self {
            owner,
            group,
            other,
        }
    }

    pub const fn read_only() -> Self {
        Self::new(
            PermissionsBits::read_only(),
            PermissionsBits::read_only(),
            PermissionsBits::read_only(),
        )
    }

    pub const fn read_write() -> Self {
        Self::new(
            PermissionsBits::read_write(),
            PermissionsBits::read_only(),
            PermissionsBits::read_only(),
        )
    }

    pub const fn all() -> Self {
        Self::new(
            PermissionsBits::all(),
            PermissionsBits::all(),
            PermissionsBits::all(),
        )
    }

    pub fn to_bits(&self) -> u16 {
        let mut bits = 0;
        bits |= (self.owner.to_bits() as u16) << 6;
        bits |= (self.group.to_bits() as u16) << 3;
        bits |= self.other.to_bits() as u16;
        bits
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Credentials {
    pub uid: u32,
    pub gid: u32,
    pub groups: Vec<u32>,
}

impl Credentials {
    pub const READ: u8 = 0b100;
    pub const WRITE: u8 = 0b010;
    pub const EXEC: u8 = 0b001;
    pub const SYS: u32 = 0;

    pub fn owner(&self) -> Owner {
        Owner {
            uid: self.uid,
            gid: self.gid,
        }
    }

    pub fn in_group(&self, gid: u32) -> bool {
        self.gid == gid || self.groups.contains(&gid)
    }

    /// No bypass, as in Plan 9: sys is held back by modes like anyone else.
    pub fn may(&self, meta: &Metadata, want: u8) -> bool {
        let bits = if meta.owner.uid == self.uid {
            meta.perms.owner
        } else if self.in_group(meta.owner.gid) {
            meta.perms.group
        } else {
            meta.perms.other
        };
        bits.to_bits() & want == want
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub kind: NodeData,
    pub perms: Permissions,
    pub owner: Owner,
    pub modified: Option<u64>,
    pub generation: u64,
}

impl Metadata {
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, NodeData::Directory)
    }

    pub fn is_file(&self) -> bool {
        matches!(self.kind, NodeData::File { .. })
    }

    pub fn is_symlink(&self) -> bool {
        matches!(self.kind, NodeData::Symlink { .. })
    }

    pub fn is_attachment(&self) -> bool {
        matches!(self.kind, NodeData::Attachment(_))
    }

    /// The file size, if this is a file whose size is known.
    pub fn size(&self) -> Option<u64> {
        match self.kind {
            NodeData::File { size } => size,
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatChanges {
    pub perms: Option<Permissions>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub size: Option<u64>,
    pub modified: Option<u64>,
    pub name: Option<String>,
}

impl Default for StatChanges {
    fn default() -> Self {
        Self {
            perms: None,
            uid: None,
            gid: None,
            size: None,
            modified: None,
            name: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// Opaque node identifier. Its meaning belongs entirely to the provider that issued it;
/// the kernel only stores and compares it.
pub struct NodeId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DirEntry {
    pub name: String,
    pub node: NodeId,
    pub kind: NodeKind,
}

pub trait Attaching {
    /// Resolved in the attaching namespace; the provider is then used without the VFS.
    fn node(&mut self, path: &str) -> Result<(Arc<dyn FileSystemProvider>, NodeId)>;
}

pub struct Unattached;

impl Attaching for Unattached {
    fn node(&mut self, _: &str) -> Result<(Arc<dyn FileSystemProvider>, NodeId)> {
        Err(FileSystemError::NotFound)
    }
}

/// A provider type defined at run time, such as one served from user space.
pub trait ProviderType: Send + Sync {
    fn attach(&self, args: &str) -> Result<Arc<dyn FileSystemProvider>>;
}

/// The same bits as `abi::poll_events`.
pub const POLL_IN: u32 = 0x01;
pub const POLL_OUT: u32 = 0x04;

pub trait FileSystemProvider: Send + Sync {
    /// Creates a new instance of the provider from the attachment arguments.
    ///
    /// This is an associated function (no `self`): there is no instance yet when the
    /// kernel needs to create one. `Self: Sized` keeps the trait usable as `dyn`.
    fn attach<A: Attaching>(args: &str, attaching: A) -> Result<Self>
    where
        Self: Sized;

    /// Returns the root node of the filesystem.
    fn root(&self) -> Result<NodeId>;
    /// Searches for the node with the given name in the directory represented by `node`.
    ///
    /// Returns the node ID of the found node, or an error if not found.
    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId>;
    /// Returns the metadata of the node represented by `node`.
    fn stat(&self, node: NodeId) -> Result<Metadata>;
    /// Reads data from the node represented by `node` into the provided buffer `buf`, starting at the given `offset`.
    ///
    /// Returns the number of bytes read, or an error if the read operation fails.
    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize>;
    /// Reads the directory entries of the directory represented by `node`, starting from the given `cursor` position.
    ///
    /// The `out` vector will be filled with the directory entries, and the function returns the new cursor position for subsequent reads, or `None` if there are no more entries.
    fn read_dir(&self, node: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>>;

    /// Writes data to the node represented by `node` from the provided buffer `buf`, starting at the given `offset`.
    ///
    /// Returns the number of bytes written, or an error if the write operation fails.
    fn write(&self, _node: NodeId, _offset: u64, _buf: &[u8]) -> Result<usize> {
        Err(FileSystemError::Unsupported)
    }
    /// Creates a new node with the given `name`, `data`, and `perms` in the directory represented by `parent`.
    ///
    /// `data` carries what the kind needs: a symlink's target or an attachment's spec.
    fn create(
        &self,
        _parent: NodeId,
        _name: &str,
        _data: NodeData,
        _perms: Permissions,
        _owner: Owner,
    ) -> Result<NodeId> {
        Err(FileSystemError::Unsupported)
    }
    /// Removes the node with the given `name` from the directory represented by `parent`.
    fn remove(&self, _parent: NodeId, _name: &str) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }
    /// Applies the fields set in `changes` to the node represented by `node`; `None` fields are left untouched.
    fn set_stat(&self, _node: NodeId, _changes: &StatChanges) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }
    fn rename(
        &self,
        _old_parent: NodeId,
        _old_name: &str,
        _new_parent: NodeId,
        _new_name: &str,
    ) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }
    /// Which of `POLL_IN` and `POLL_OUT` would not block on `node`.
    fn poll(&self, _node: NodeId) -> Result<u32> {
        Ok(POLL_IN | POLL_OUT)
    }
    /// How often, in milliseconds, to ask `poll` again while waiting.
    fn poll_period(&self) -> u64 {
        1
    }
    /// Called once when the VFS stops using this instance, before dropping it:
    /// flush pending state and release the backing resources.
    fn detach(&self) -> Result<()> {
        Ok(())
    }
}
