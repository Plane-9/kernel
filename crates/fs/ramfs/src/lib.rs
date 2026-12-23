//! Ramfs
//!
//! A simple in-memory filesystem provider.

#![no_std]
extern crate alloc;

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    vec::Vec,
};

use fsp::{
    AttachSpec, Attaching, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData,
    NodeId, NodeKind, Owner, Permissions, Result, StatChanges,
};

pub struct RamFsProvider {
    inner: spin::Mutex<RamFs>,
}

impl FileSystemProvider for RamFsProvider {
    /// `args` is not used: every attachment spec with a distinct `args` gets its own, empty tree.
    fn attach<A: Attaching>(_args: &str, _: A) -> Result<Self> {
        Ok(Self {
            inner: spin::Mutex::new(RamFs::new()),
        })
    }

    fn root(&self) -> Result<NodeId> {
        Ok(RamFs::ROOT)
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        self.inner.lock().walk(node, name)
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        self.inner.lock().stat(node)
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.inner.lock().read(node, offset, buf)
    }

    fn read_dir(&self, node: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        self.inner.lock().read_dir(node, cursor, out)
    }

    fn write(&self, node: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        self.inner.lock().write(node, offset, buf)
    }

    fn create(
        &self,
        parent: NodeId,
        name: &str,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    ) -> Result<NodeId> {
        self.inner.lock().create(parent, name, data, perms, owner)
    }

    fn remove(&self, parent: NodeId, name: &str) -> Result<()> {
        self.inner.lock().remove(parent, name)
    }

    fn set_stat(&self, node: NodeId, changes: &StatChanges) -> Result<()> {
        self.inner.lock().set_stat(node, changes)
    }

    fn rename(
        &self,
        old_parent: NodeId,
        old_name: &str,
        new_parent: NodeId,
        new_name: &str,
    ) -> Result<()> {
        self.inner
            .lock()
            .rename(old_parent, old_name, new_parent, new_name)
    }
}

enum Content {
    Directory(BTreeMap<String, NodeId>),
    File(Vec<u8>),
    Symlink(String),
    Attachment(AttachSpec),
}

struct FsNode {
    /// The directory containing this node; the root is its own parent. Needed for rename.
    parent: NodeId,
    perms: Permissions,
    owner: Owner,
    modified: Option<u64>,
    content: Content,
}

impl FsNode {
    fn kind(&self) -> NodeKind {
        match self.content {
            Content::Directory(_) => NodeKind::Directory,
            Content::File(_) => NodeKind::File,
            Content::Symlink(_) => NodeKind::Symlink,
            Content::Attachment(_) => NodeKind::Attachment,
        }
    }
}

struct RamFs {
    nodes: BTreeMap<NodeId, FsNode>,
    next_node_id: u64,
}

/// Rejects names that cannot be a single path component.
fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        Err(FileSystemError::InvalidPath)
    } else {
        Ok(())
    }
}

/// Grows `data` with zeros to `len` bytes, reporting allocation failure instead of panicking.
fn grow(data: &mut Vec<u8>, len: usize) -> Result<()> {
    if len > data.len() {
        data.try_reserve(len - data.len())
            .map_err(|_| FileSystemError::NoSpace)?;
        data.resize(len, 0);
    }
    Ok(())
}

fn to_len(size: u64) -> Result<usize> {
    usize::try_from(size).map_err(|_| FileSystemError::NoSpace)
}

impl RamFs {
    const ROOT: NodeId = NodeId(1);

    fn new() -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            Self::ROOT,
            FsNode {
                parent: Self::ROOT,
                perms: Permissions::all(),
                owner: Owner::default(),
                modified: None,
                content: Content::Directory(BTreeMap::new()),
            },
        );
        Self {
            nodes,
            next_node_id: Self::ROOT.0 + 1,
        }
    }

    fn node(&self, id: NodeId) -> Result<&FsNode> {
        self.nodes.get(&id).ok_or(FileSystemError::Stale)
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut FsNode> {
        self.nodes.get_mut(&id).ok_or(FileSystemError::Stale)
    }

    fn children(&self, dir: NodeId) -> Result<&BTreeMap<String, NodeId>> {
        match &self.node(dir)?.content {
            Content::Directory(children) => Ok(children),
            _ => Err(FileSystemError::NotADirectory),
        }
    }

    fn children_mut(&mut self, dir: NodeId) -> Result<&mut BTreeMap<String, NodeId>> {
        match &mut self.node_mut(dir)?.content {
            Content::Directory(children) => Ok(children),
            _ => Err(FileSystemError::NotADirectory),
        }
    }

    fn walk(&self, dir: NodeId, name: &str) -> Result<NodeId> {
        self.children(dir)?
            .get(name)
            .copied()
            .ok_or(FileSystemError::NotFound)
    }

    fn stat(&self, id: NodeId) -> Result<Metadata> {
        let node = self.node(id)?;
        let kind = match &node.content {
            Content::Directory(_) => NodeData::Directory,
            Content::File(data) => NodeData::File {
                size: Some(data.len() as u64),
            },
            Content::Symlink(target) => NodeData::Symlink {
                target: target.clone(),
            },
            Content::Attachment(spec) => NodeData::Attachment(spec.clone()),
        };
        Ok(Metadata {
            kind,
            perms: node.perms,
            owner: node.owner,
            modified: node.modified,
            generation: 0,
        })
    }

    fn read(&self, id: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let Content::File(data) = &self.node(id)?.content else {
            return Err(FileSystemError::IsADirectory);
        };
        let start = match usize::try_from(offset) {
            Ok(start) if start < data.len() => start,
            _ => return Ok(0),
        };
        let len = buf.len().min(data.len() - start);
        buf[..len].copy_from_slice(&data[start..start + len]);
        Ok(len)
    }

    /// Returns every remaining entry in one call; the cursor is the index of the next entry.
    fn read_dir(&self, dir: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        let children = self.children(dir)?;
        for (name, &node) in children.iter().skip(cursor as usize) {
            out.push(DirEntry {
                name: name.clone(),
                node,
                kind: self.node(node)?.kind(),
            });
        }
        Ok(None)
    }

    /// Writing past the end fills the gap with zeros.
    fn write(&mut self, id: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        let Content::File(data) = &mut self.node_mut(id)?.content else {
            return Err(FileSystemError::IsADirectory);
        };
        let start = to_len(offset)?;
        let end = start
            .checked_add(buf.len())
            .ok_or(FileSystemError::NoSpace)?;
        grow(data, end)?;
        data[start..end].copy_from_slice(buf);
        Ok(buf.len())
    }

    fn create(
        &mut self,
        parent: NodeId,
        name: &str,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    ) -> Result<NodeId> {
        validate_name(name)?;
        if self.children(parent)?.contains_key(name) {
            return Err(FileSystemError::AlreadyExists);
        }

        let content = match data {
            NodeData::Directory => Content::Directory(BTreeMap::new()),
            NodeData::File { size } => {
                let mut bytes = Vec::new();
                grow(&mut bytes, to_len(size.unwrap_or(0))?)?;
                Content::File(bytes)
            }
            NodeData::Symlink { target } => Content::Symlink(target),
            NodeData::Attachment(spec) => Content::Attachment(spec),
        };

        let id = NodeId(self.next_node_id);
        self.next_node_id += 1;
        self.nodes.insert(
            id,
            FsNode {
                parent,
                perms,
                owner,
                modified: None,
                content,
            },
        );
        self.children_mut(parent)?.insert(name.to_string(), id);
        Ok(id)
    }

    /// Removes a node. Directories must be empty, so no subtree is ever left unreachable.
    fn remove(&mut self, parent: NodeId, name: &str) -> Result<()> {
        let id = self.walk(parent, name)?;
        if let Content::Directory(children) = &self.node(id)?.content {
            if !children.is_empty() {
                return Err(FileSystemError::NotEmpty);
            }
        }
        self.children_mut(parent)?.remove(name);
        self.nodes.remove(&id);
        Ok(())
    }

    /// Moves an entry, replacing a file or an empty directory already there.
    fn rename(
        &mut self,
        old_parent: NodeId,
        old_name: &str,
        new_parent: NodeId,
        new_name: &str,
    ) -> Result<()> {
        validate_name(new_name)?;
        let id = self.walk(old_parent, old_name)?;
        let existing = self.children(new_parent)?.get(new_name).copied();
        let is_dir = self.node(id)?.kind() == NodeKind::Directory;
        if is_dir {
            // A directory can't move inside itself.
            let mut current = new_parent;
            while current != Self::ROOT {
                if current == id {
                    return Err(FileSystemError::InvalidArgument);
                }
                current = self.node(current)?.parent;
            }
        }
        if let Some(existing) = existing {
            if existing == id {
                return Ok(());
            }
            match &self.node(existing)?.content {
                Content::Directory(_) if !is_dir => return Err(FileSystemError::IsADirectory),
                Content::Directory(children) if !children.is_empty() => {
                    return Err(FileSystemError::NotEmpty);
                }
                Content::Directory(_) => {}
                _ if is_dir => return Err(FileSystemError::NotADirectory),
                _ => {}
            }
            self.nodes.remove(&existing);
        }
        self.children_mut(old_parent)?.remove(old_name);
        self.children_mut(new_parent)?.insert(new_name.into(), id);
        self.node_mut(id)?.parent = new_parent;
        Ok(())
    }

    /// Checks every change first and only then applies them, so a failed call changes nothing.
    fn set_stat(&mut self, id: NodeId, changes: &StatChanges) -> Result<()> {
        let node = self.node(id)?;
        let parent = node.parent;

        let new_len = match changes.size {
            None => None,
            Some(size) => match node.content {
                Content::File(_) => Some(to_len(size)?),
                Content::Directory(_) => return Err(FileSystemError::IsADirectory),
                _ => return Err(FileSystemError::Unsupported),
            },
        };

        // The current name is needed to move the entry; finding it also validates the rename.
        let rename = match &changes.name {
            None => None,
            Some(new_name) => {
                if id == Self::ROOT {
                    return Err(FileSystemError::InvalidPath);
                }
                validate_name(new_name)?;
                let siblings = self.children(parent)?;
                let old_name = siblings
                    .iter()
                    .find(|&(_, &child)| child == id)
                    .map(|(name, _)| name.clone())
                    .expect("node is listed in its parent");
                if old_name != *new_name && siblings.contains_key(new_name.as_str()) {
                    return Err(FileSystemError::AlreadyExists);
                }
                Some((old_name, new_name.clone()))
            }
        };

        if let Some(len) = new_len {
            let Content::File(data) = &mut self.node_mut(id)?.content else {
                unreachable!()
            };
            grow(data, len)?; // The only step that can still fail, so it runs first.
            data.truncate(len);
        }
        if let Some((old_name, new_name)) = rename {
            let siblings = self.children_mut(parent)?;
            siblings.remove(&old_name);
            siblings.insert(new_name, id);
        }
        let node = self.node_mut(id)?;
        if let Some(perms) = changes.perms {
            node.perms = perms;
        }
        if let Some(uid) = changes.uid {
            node.owner.uid = uid;
        }
        if let Some(gid) = changes.gid {
            node.owner.gid = gid;
        }
        if let Some(modified) = changes.modified {
            node.modified = Some(modified);
        }
        Ok(())
    }
}
