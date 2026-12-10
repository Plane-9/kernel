// SPDX-License-Identifier: MPL-2.0

//! The Virtual File System: glues provider instances together through attachments.
//!
//! Construction is split in two steps so that a `Vfs` without a root cannot exist:
//!
//! ```ignore
//! let mut builder = VfsBuilder::new();
//! builder.register::<RamFs>("ramfs");
//! builder.register::<ProcFs>("proc");
//! let vfs = builder.build(AttachSpec { provider: "ramfs".into(), args: "".into() })?;
//! ```

use alloc::{
    borrow::ToOwned,
    collections::BTreeMap,
    string::String,
    sync::Arc,
    vec,
    vec::Vec,
};

use crate::contract::{
    AttachSpec, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId,
    Permissions, Result, StatChanges,
};

/// Maximum number of attachments and symlinks a single resolution may follow.
/// Protects against cycles such as a symlink pointing to itself.
pub const MAX_REDIRECTS: usize = 40;

/// Identifies a running provider instance. Assigned by the VFS; providers never see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId(u64);

/// A node somewhere in the whole tree: which instance it belongs to and its ID inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Node {
    pub instance: InstanceId,
    pub id: NodeId,
}

/// Builds a provider instance from attachment arguments.
pub type Constructor = fn(&str) -> Result<Arc<dyn FileSystemProvider>>;

/// Adapts `P::attach` to the type-erased `Constructor` stored in the registry.
fn construct<P: FileSystemProvider + 'static>(args: &str) -> Result<Arc<dyn FileSystemProvider>> {
    Ok(Arc::new(P::attach(args)?))
}

/// First construction step: register providers, then pick the root.
pub struct VfsBuilder {
    registry: BTreeMap<String, Constructor>,
}

impl VfsBuilder {
    pub fn new() -> Self {
        Self { registry: BTreeMap::new() }
    }

    /// Registers provider type `P` under `name`, the name attachments refer to.
    pub fn register<P: FileSystemProvider + 'static>(&mut self, name: &str) -> &mut Self {
        self.register_constructor(name, construct::<P>)
    }

    /// Registers a custom constructor, for providers that need more than `P::attach`.
    pub fn register_constructor(&mut self, name: &str, constructor: Constructor) -> &mut Self {
        self.registry.insert(name.to_owned(), constructor);
        self
    }

    /// Instantiates the root provider from `root` and returns the finished VFS.
    pub fn build(self, root: AttachSpec) -> Result<Vfs> {
        let mut vfs = Vfs {
            registry: self.registry,
            instances: BTreeMap::new(),
            by_spec: BTreeMap::new(),
            next_instance_id: 0,
            // Placeholder, replaced right below once the root instance exists.
            root: Node { instance: InstanceId(0), id: NodeId(0) },
        };

        let instance = vfs.get_or_attach(&root)?;
        let id = vfs.provider(instance)?.root()?;
        vfs.root = Node { instance, id };

        Ok(vfs)
    }
}

impl Default for VfsBuilder {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Vfs {
    /// Provider type name → constructor.
    registry: BTreeMap<String, Constructor>,
    /// Running instances.
    instances: BTreeMap<InstanceId, Arc<dyn FileSystemProvider>>,
    /// Spec → running instance. Two attachments with the same spec share one instance,
    /// so the same disk partition is never driven by two providers at once.
    by_spec: BTreeMap<AttachSpec, InstanceId>,
    next_instance_id: u64,
    root: Node,
}

impl Vfs {
    /// The root node of the whole tree (`/`).
    pub fn root(&self) -> Node {
        self.root
    }

    /// Resolves an absolute path, following attachments and symlinks, including on the last component.
    pub fn resolve(&mut self, path: &str) -> Result<Node> {
        self.resolve_with(path, true)
    }

    /// Resolves an absolute path without following the last component if it is an attachment
    /// or a symlink. Use it to inspect, edit or remove the redirect itself.
    pub fn resolve_no_follow(&mut self, path: &str) -> Result<Node> {
        self.resolve_with(path, false)
    }

    fn resolve_with(&mut self, path: &str, follow_last: bool) -> Result<Node> {
        if !path.starts_with('/') {
            return Err(FileSystemError::InvalidPath);
        }

        // The stack records the route taken, so `..` can leave a provider's root and land
        // back in the parent provider without providers knowing about each other.
        let mut stack = vec![self.root];
        let mut redirects = 0;
        self.walk_path(&mut stack, path, follow_last, &mut redirects)?;

        Ok(*stack.last().expect("resolution stack is never empty"))
    }

    fn walk_path(
        &mut self,
        stack: &mut Vec<Node>,
        path: &str,
        follow_last: bool,
        redirects: &mut usize,
    ) -> Result<()> {
        let mut components = path.split('/').filter(|c| !c.is_empty()).peekable();

        while let Some(name) = components.next() {
            let is_last = components.peek().is_none();

            match name {
                "." => continue,
                ".." => {
                    if stack.len() > 1 {
                        stack.pop();
                    }
                    continue;
                }
                _ => {}
            }

            let current = *stack.last().expect("resolution stack is never empty");
            let provider = self.provider(current.instance)?;
            let id = provider.walk(current.id, name)?;
            let node = Node { instance: current.instance, id };

            if is_last && !follow_last {
                stack.push(node);
                continue;
            }

            match provider.stat(id)?.kind {
                NodeData::Attachment(spec) => {
                    Self::count_redirect(redirects)?;
                    let instance = self.get_or_attach(&spec)?;
                    let id = self.provider(instance)?.root()?;
                    stack.push(Node { instance, id });
                }
                NodeData::Symlink { target } => {
                    Self::count_redirect(redirects)?;
                    // Absolute targets start over from `/`; relative ones from the link's directory,
                    // which is the current top of the stack.
                    if target.starts_with('/') {
                        stack.truncate(1);
                    }
                    self.walk_path(stack, &target, true, redirects)?;
                }
                NodeData::File { .. } | NodeData::Directory => stack.push(node),
            }
        }

        Ok(())
    }

    fn count_redirect(redirects: &mut usize) -> Result<()> {
        *redirects += 1;
        if *redirects > MAX_REDIRECTS {
            Err(FileSystemError::TooManyRedirects)
        } else {
            Ok(())
        }
    }

    /// Returns the running instance for `spec`, creating it from the registry if needed.
    fn get_or_attach(&mut self, spec: &AttachSpec) -> Result<InstanceId> {
        if let Some(&instance) = self.by_spec.get(spec) {
            return Ok(instance);
        }

        let constructor = self
            .registry
            .get(&spec.provider)
            .ok_or(FileSystemError::UnknownProvider)?;
        // TODO: trust policy, i.e. whether the attachment's provider may start `spec.provider`.
        let provider = constructor(&spec.args)?;

        let instance = InstanceId(self.next_instance_id);
        self.next_instance_id += 1;
        self.instances.insert(instance, provider);
        self.by_spec.insert(spec.clone(), instance);

        Ok(instance)
    }

    /// Cloning the `Arc` releases the borrow on `self`, so callers can keep using the provider
    /// while attaching new instances.
    fn provider(&self, instance: InstanceId) -> Result<Arc<dyn FileSystemProvider>> {
        self.instances
            .get(&instance)
            .cloned()
            .ok_or(FileSystemError::Stale)
    }

    // Node operations: forward to the provider that owns the node.

    pub fn stat(&self, node: Node) -> Result<Metadata> {
        self.provider(node.instance)?.stat(node.id)
    }

    pub fn read(&self, node: Node, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.provider(node.instance)?.read(node.id, offset, buf)
    }

    pub fn write(&self, node: Node, offset: u64, buf: &[u8]) -> Result<usize> {
        self.provider(node.instance)?.write(node.id, offset, buf)
    }

    /// Reads one page of entries; see `FileSystemProvider::read_dir`. Entry IDs belong to
    /// `dir.instance`; an entry of kind `Attachment` is the attachment node itself, not the
    /// attached root. Resolve its path to enter it.
    pub fn read_dir(&self, dir: Node, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        self.provider(dir.instance)?.read_dir(dir.id, cursor, out)
    }

    /// Reads every entry of `dir`, following the cursor until the provider is done.
    pub fn read_dir_all(&self, dir: Node) -> Result<Vec<DirEntry>> {
        let provider = self.provider(dir.instance)?;
        let mut entries = Vec::new();
        let mut cursor = 0;
        while let Some(next) = provider.read_dir(dir.id, cursor, &mut entries)? {
            cursor = next;
        }
        Ok(entries)
    }

    pub fn create(
        &self,
        parent: Node,
        name: &str,
        data: NodeData,
        perms: Permissions,
    ) -> Result<Node> {
        let id = self.provider(parent.instance)?.create(parent.id, name, data, perms)?;
        Ok(Node { instance: parent.instance, id })
    }

    /// Removes `name` from `parent`. Removing an attachment only removes the node;
    /// the attached instance keeps running, since other attachments may share it.
    pub fn remove(&self, parent: Node, name: &str) -> Result<()> {
        self.provider(parent.instance)?.remove(parent.id, name)
    }

    pub fn set_stat(&self, node: Node, changes: &StatChanges) -> Result<()> {
        self.provider(node.instance)?.set_stat(node.id, changes)
    }
}
