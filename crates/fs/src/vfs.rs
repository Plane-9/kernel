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
    collections::{BTreeMap, BTreeSet},
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};

use crate::contract::{
    AttachSpec, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId,
    NodeKind, Permissions, Result, StatChanges,
};
use crate::ns::Namespace;
use crate::path::Path;

/// Maximum number of attachments and symlinks a single resolution may follow.
/// Protects against cycles such as a symlink pointing to itself.
pub const MAX_REDIRECTS: usize = 40;

/// Identifies a running provider instance. Assigned by the VFS; providers never see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId(pub u64);

/// A node somewhere in the whole tree: which instance it belongs to and its ID inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Node {
    pub instance: InstanceId,
    pub id: NodeId,
}

/// A node together with the path the lookup actually took to reach it: symlinks are
/// replaced by their targets and `..` is applied to the real parent.
///
/// The path is not stored in `Node` itself because a node can have several paths
/// (a shared attachment, symlinks), and so `Node` stays `Copy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub node: Node,
    pub path: Path,
}

/// One step of a route: the node the path reached, and what the namespace shows in its place.
struct Level {
    node: Node,
    /// Tried in order; empty when the namespace voids `node`.
    candidates: Vec<Node>,
}

impl Level {
    fn new(ns: &Namespace, node: Node) -> Self {
        Self {
            node,
            candidates: ns.route(&node).to_vec(),
        }
    }
}

/// The route taken while resolving: every level passed through and the name used to enter it.
/// `levels[0]` is the root; `names[i]` is the name that led to `levels[i + 1]`.
struct Route {
    levels: Vec<Level>,
    names: Vec<String>,
}

impl Route {
    fn new(ns: &Namespace, root: Node) -> Self {
        Self {
            levels: vec![Level::new(ns, root)],
            names: Vec::new(),
        }
    }

    fn last(&self) -> &Level {
        self.levels.last().expect("route always holds the root")
    }

    fn candidates(&self) -> &[Node] {
        &self.last().candidates
    }

    fn push(&mut self, ns: &Namespace, node: Node, name: &str) {
        self.levels.push(Level::new(ns, node));
        self.names.push(name.to_owned());
    }

    /// `..`: at the root, stays at the root.
    fn pop(&mut self) {
        if self.names.pop().is_some() {
            self.levels.pop();
        }
    }

    fn to_root(&mut self) {
        self.levels.truncate(1);
        self.names.clear();
    }

    fn path(&self) -> Path {
        Path::from_components(self.names.iter().map(String::as_str))
    }

    /// Where the path leads: the first candidate of the last level.
    fn into_located(self) -> Result<Located> {
        let node = *self.candidates().first().ok_or(FileSystemError::NotFound)?;
        Ok(Located {
            node,
            path: self.path(),
        })
    }

    /// The last node before shadowing: what a namespace rule covering this path is keyed on.
    fn into_target(self) -> Located {
        Located {
            node: self.last().node,
            path: self.path(),
        }
    }
}

/// Size of each chunk `read_to_end` asks a provider for.
const READ_CHUNK: usize = 512;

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
        Self {
            registry: BTreeMap::new(),
        }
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
            root: Node {
                instance: InstanceId(0),
                id: NodeId(0),
            },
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
    pub fn resolve(&mut self, path: impl AsRef<str>) -> Result<Node> {
        Ok(self.locate(path)?.node)
    }

    /// Resolves an absolute path without following the last component if it is an attachment
    /// or a symlink. Use it to inspect, edit or remove the redirect itself.
    pub fn resolve_no_follow(&mut self, path: impl AsRef<str>) -> Result<Node> {
        Ok(self.locate_no_follow(path)?.node)
    }

    /// Like `resolve`, also returning the real path to the node.
    pub fn locate(&mut self, path: impl AsRef<str>) -> Result<Located> {
        self.locate_with(&Namespace::new(), path.as_ref(), true)
    }

    /// Like `resolve_no_follow`, also returning the real path to the node.
    pub fn locate_no_follow(&mut self, path: impl AsRef<str>) -> Result<Located> {
        self.locate_with(&Namespace::new(), path.as_ref(), false)
    }

    /// Like `resolve`, applying the shadowings of `ns` at every step.
    pub fn resolve_in(&mut self, ns: &Namespace, path: impl AsRef<str>) -> Result<Node> {
        Ok(self.locate_in(ns, path)?.node)
    }

    /// Like `resolve_no_follow`, applying the shadowings of `ns` at every step.
    pub fn resolve_no_follow_in(&mut self, ns: &Namespace, path: impl AsRef<str>) -> Result<Node> {
        Ok(self.locate_no_follow_in(ns, path)?.node)
    }

    /// Like `locate`, applying the shadowings of `ns` at every step.
    pub fn locate_in(&mut self, ns: &Namespace, path: impl AsRef<str>) -> Result<Located> {
        self.locate_with(ns, path.as_ref(), true)
    }

    /// Like `locate_no_follow`, applying the shadowings of `ns` at every step.
    pub fn locate_no_follow_in(
        &mut self,
        ns: &Namespace,
        path: impl AsRef<str>,
    ) -> Result<Located> {
        self.locate_with(ns, path.as_ref(), false)
    }

    /// The node a namespace rule over `path` must be keyed on: resolved through `ns`,
    /// except that the shadowings of the last node itself are not applied.
    pub fn locate_target_in(&mut self, ns: &Namespace, path: impl AsRef<str>) -> Result<Located> {
        Ok(self.route(ns, path.as_ref(), true)?.into_target())
    }

    fn locate_with(&mut self, ns: &Namespace, path: &str, follow_last: bool) -> Result<Located> {
        self.route(ns, path, follow_last)?.into_located()
    }

    fn route(&mut self, ns: &Namespace, path: &str, follow_last: bool) -> Result<Route> {
        if !path.starts_with('/') {
            return Err(FileSystemError::InvalidPath);
        }

        // The route records where the lookup came from, so `..` can leave a provider's root
        // and land back in the parent provider without providers knowing about each other.
        let mut route = Route::new(ns, self.root);
        let mut redirects = 0;
        self.walk_path(ns, &mut route, path, follow_last, &mut redirects)?;

        Ok(route)
    }

    fn walk_path(
        &mut self,
        ns: &Namespace,
        route: &mut Route,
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
                    // A voided directory cannot be left either, since it cannot be entered.
                    if route.candidates().is_empty() {
                        return Err(FileSystemError::NotFound);
                    }
                    route.pop();
                    continue;
                }
                _ => {}
            }

            let (provider, node) = self.walk_candidates(route.candidates(), name)?;

            if is_last && !follow_last {
                route.push(ns, node, name);
                continue;
            }

            match provider.stat(node.id)?.kind {
                NodeData::Attachment(spec) => {
                    Self::count_redirect(redirects)?;
                    let instance = self.get_or_attach(&spec)?;
                    let id = self.provider(instance)?.root()?;
                    // Same name in the path, but the node is the attached instance's root.
                    route.push(ns, Node { instance, id }, name);
                }
                NodeData::Symlink { target } => {
                    Self::count_redirect(redirects)?;
                    // Absolute targets start over from `/`; relative ones from the link's directory,
                    // which is the current top of the route.
                    if target.starts_with('/') {
                        route.to_root();
                    }
                    self.walk_path(ns, route, &target, true, redirects)?;
                }
                NodeData::File { .. } | NodeData::Directory => route.push(ns, node, name),
            }
        }

        Ok(())
    }

    /// Walks `name` in the first of `dirs` that has it. Fails with the first candidate's error.
    fn walk_candidates(
        &self,
        dirs: &[Node],
        name: &str,
    ) -> Result<(Arc<dyn FileSystemProvider>, Node)> {
        let mut first_err = None;
        for dir in dirs {
            let provider = self.provider(dir.instance)?;
            match provider.walk(dir.id, name) {
                Ok(id) => {
                    let node = Node {
                        instance: dir.instance,
                        id,
                    };
                    return Ok((provider, node));
                }
                Err(err) => {
                    first_err.get_or_insert(err);
                }
            }
        }
        Err(first_err.unwrap_or(FileSystemError::NotFound))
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
    pub fn provider(&self, instance: InstanceId) -> Result<Arc<dyn FileSystemProvider>> {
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
        let id = self
            .provider(parent.instance)?
            .create(parent.id, name, data, perms)?;
        Ok(Node {
            instance: parent.instance,
            id,
        })
    }

    /// Removes `name` from `parent`. Removing an attachment only removes the node;
    /// the attached instance keeps running, since other attachments may share it.
    pub fn remove(&self, parent: Node, name: &str) -> Result<()> {
        self.provider(parent.instance)?.remove(parent.id, name)
    }

    pub fn set_stat(&self, node: Node, changes: &StatChanges) -> Result<()> {
        self.provider(node.instance)?.set_stat(node.id, changes)
    }

    pub fn rename(
        &self,
        old_parent: Node,
        old_name: &str,
        new_parent: Node,
        new_name: &str,
    ) -> Result<()> {
        if old_parent.instance != new_parent.instance {
            return Err(FileSystemError::CrossFsp);
        }
        if old_parent == new_parent {
            if old_name == new_name {
                return Ok(());
            }

            let file = self
                .provider(old_parent.instance)?
                .walk(old_parent.id, old_name)?;
            self.set_stat(
                Node {
                    instance: old_parent.instance,
                    id: file,
                },
                &StatChanges {
                    name: Some(new_name.to_string()),
                    ..Default::default()
                },
            )?;
            return Ok(());
        }
        self.provider(old_parent.instance)?
            .rename(old_parent.id, old_name, new_parent.id, new_name)
    }

    /// Reads a whole file. Works for files whose size is unknown (`size: None`), since it
    /// reads until the provider returns 0 bytes.
    pub fn read_to_end(&self, node: Node) -> Result<Vec<u8>> {
        let provider = self.provider(node.instance)?;
        let mut data = Vec::new();
        loop {
            let start = data.len();
            data.resize(start + READ_CHUNK, 0);
            let read = provider.read(node.id, start as u64, &mut data[start..])?;
            data.truncate(start + read);
            if read == 0 {
                return Ok(data);
            }
        }
    }

    /// Writes all of `data` at `offset`, repeating if the provider accepts less at a time.
    pub fn write_all(&self, node: Node, offset: u64, data: &[u8]) -> Result<()> {
        let provider = self.provider(node.instance)?;
        let mut written = 0;
        while written < data.len() {
            let n = provider.write(node.id, offset + written as u64, &data[written..])?;
            if n == 0 {
                return Err(FileSystemError::WriteZero);
            }
            written += n;
        }
        Ok(())
    }

    /// Creates the last component of `path` inside its parent, which must already exist.
    /// Creating `/` is `AlreadyExists`.
    pub fn create_at(
        &mut self,
        path: &Path,
        data: NodeData,
        perms: Permissions,
    ) -> Result<Located> {
        self.create_at_in(&Namespace::new(), path, data, perms)
    }

    /// Like `create_at`, through `ns`: a union creates in its first member,
    /// and a voided path is `PermissionDenied`.
    pub fn create_at_in(
        &mut self,
        ns: &Namespace,
        path: &Path,
        data: NodeData,
        perms: Permissions,
    ) -> Result<Located> {
        let (parent, name) = path.split().ok_or(FileSystemError::AlreadyExists)?;
        if let Ok(target) = self.locate_target_in(ns, path)
            && ns.route(&target.node).is_empty()
        {
            return Err(FileSystemError::PermissionDenied);
        }
        let parent = self.locate_in(ns, &parent)?;
        let node = self.create(parent.node, name, data, perms)?;
        Ok(Located {
            node,
            path: parent.path.join(name),
        })
    }

    /// Removes the last component of `path` from its parent. An attachment or symlink there
    /// is removed itself, not what it points to. Removing `/` is `InvalidPath`.
    pub fn remove_at(&mut self, path: &Path) -> Result<()> {
        self.remove_at_in(&Namespace::new(), path)
    }

    /// Like `remove_at`, through `ns`: removes from the union member that holds the name.
    /// A voided path is `NotFound`; a shadowed one is `PermissionDenied`, since removing
    /// would hit the hidden original instead of what the path shows.
    pub fn remove_at_in(&mut self, ns: &Namespace, path: &Path) -> Result<()> {
        let (parent, name) = path.split().ok_or(FileSystemError::InvalidPath)?;
        // A dangling symlink or broken attachment fails here, but can still be removed.
        if let Ok(target) = self.locate_target_in(ns, path) {
            match ns.route(&target.node) {
                [] => return Err(FileSystemError::NotFound),
                [node] if *node == target.node => {}
                _ => return Err(FileSystemError::PermissionDenied),
            }
        }
        let dirs = self.route(ns, parent.as_ref(), true)?.candidates().to_vec();
        for dir in &dirs {
            if self.provider(dir.instance)?.walk(dir.id, name).is_ok() {
                return self.remove(*dir, name);
            }
        }
        Err(FileSystemError::NotFound)
    }

    /// Every entry of the directory at `path`, through `ns`: a union lists each member's
    /// entries, the first of each name winning, and voided entries are hidden.
    pub fn read_dir_in(&mut self, ns: &Namespace, path: impl AsRef<str>) -> Result<Vec<DirEntry>> {
        let dirs = self.route(ns, path.as_ref(), true)?.candidates().to_vec();
        if dirs.is_empty() {
            return Err(FileSystemError::NotFound);
        }
        let mut seen = BTreeSet::new();
        let mut entries = Vec::new();
        for dir in dirs {
            for entry in self.read_dir_all(dir)? {
                if seen.insert(entry.name.clone()) && !self.is_voided(ns, dir.instance, &entry) {
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }

    /// Whether `ns` voids `entry`, looked up as walking would: attachments by their root.
    fn is_voided(&mut self, ns: &Namespace, instance: InstanceId, entry: &DirEntry) -> bool {
        let mut node = Node {
            instance,
            id: entry.node,
        };
        if entry.kind == NodeKind::Attachment {
            let root = self.stat(node).and_then(|meta| match meta.kind {
                NodeData::Attachment(spec) => {
                    let instance = self.get_or_attach(&spec)?;
                    let id = self.provider(instance)?.root()?;
                    Ok(Node { instance, id })
                }
                _ => Err(FileSystemError::Stale),
            });
            match root {
                Ok(root) => node = root,
                Err(_) => return false,
            }
        }
        ns.route(&node).is_empty()
    }
}
