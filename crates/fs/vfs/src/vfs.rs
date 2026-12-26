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
    sync::{Arc, Weak},
    vec,
    vec::Vec,
};

use crate::ns::{Namespace, NsSource, ProviderAttach};
use crate::path::Path;
use fsp::{
    AttachSpec, Attaching, Credentials, DirEntry, FileSystemError, FileSystemProvider, Metadata,
    NodeData, NodeId, NodeKind, Owner, Permissions, ProviderType, Result, StatChanges,
};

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

/// One step of a route: the node the path reached, and what is shown in its place.
struct Level {
    node: Node,
    /// The members of the union, in lookup order; empty when the namespace voids `node`.
    candidates: Vec<Node>,
}

/// What a name leads to, before namespace rules.
enum Found {
    /// The visible node first, then the directories it merges with. Never empty.
    Nodes(Vec<Node>),
    Symlink(String),
}

fn push_unique(nodes: &mut Vec<Node>, node: Node) {
    if !nodes.contains(&node) {
        nodes.push(node);
    }
}

/// The route taken while resolving: every level passed through and the name used to enter it.
/// `levels[0]` is the root; `names[i]` is the name that led to `levels[i + 1]`.
struct Route {
    levels: Vec<Level>,
    names: Vec<String>,
}

impl Route {
    fn last(&self) -> &Level {
        self.levels.last().expect("route always holds the root")
    }

    fn candidates(&self) -> &[Node] {
        &self.last().candidates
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

type Constructor = fn(&str, Attacher) -> Result<Arc<dyn FileSystemProvider>>;

fn construct<P: FileSystemProvider + 'static>(
    args: &str,
    attaching: Attacher,
) -> Result<Arc<dyn FileSystemProvider>> {
    Ok(Arc::new(P::attach(args, attaching)?))
}

/// The specs being attached by the resolution that led here, innermost first.
struct Chain<'a> {
    spec: &'a AttachSpec,
    next: Option<&'a Chain<'a>>,
}

#[derive(Clone, Copy)]
struct Cx<'a> {
    ns: &'a Namespace,
    cred: Option<&'a Credentials>,
    chain: Option<&'a Chain<'a>>,
}

impl<'a> Cx<'a> {
    fn new(ns: &'a Namespace, cred: Option<&'a Credentials>) -> Self {
        Self {
            ns,
            cred,
            chain: None,
        }
    }

    fn attaching(&self, spec: &AttachSpec) -> bool {
        let mut link = self.chain;
        while let Some(chain) = link {
            if chain.spec == spec {
                return true;
            }
            link = chain.next;
        }
        false
    }
}

struct Attacher<'a> {
    vfs: &'a Vfs,
    cx: Cx<'a>,
}

impl Attaching for Attacher<'_> {
    fn node(&mut self, path: &str) -> Result<(Arc<dyn FileSystemProvider>, NodeId)> {
        let node = self.vfs.locate_with(self.cx, path, true)?.node;
        Ok((self.vfs.provider(node.instance)?, node.id))
    }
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
        self.registry.insert(name.to_owned(), construct::<P>);
        self
    }

    /// Instantiates the root provider from `root` and returns the finished VFS.
    pub fn build(self, root: AttachSpec) -> Result<Vfs> {
        let mut vfs = Vfs {
            registry: self.registry,
            state: spin::Mutex::new(State {
                instances: BTreeMap::new(),
                by_spec: BTreeMap::new(),
                mounts: BTreeMap::new(),
                defined: BTreeMap::new(),
                next_instance_id: 0,
            }),
            // Placeholder, replaced right below once the root instance exists.
            root: Node {
                instance: InstanceId(0),
                id: NodeId(0),
            },
        };

        let instance = vfs.get_or_attach(Cx::new(&Namespace::new(), None), &root)?;
        vfs.root = vfs.root_of(instance)?;

        Ok(vfs)
    }
}

impl Default for VfsBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Only held for a moment: providers are never called with it held.
struct State {
    instances: BTreeMap<InstanceId, Arc<dyn FileSystemProvider>>,
    /// Spec → running instance. Two attachments with the same spec share one instance.
    /// Namespace provider mounts are not listed here: each has its own instance.
    by_spec: BTreeMap<AttachSpec, InstanceId>,
    /// Instances started for namespace provider mounts; released once the mount is gone.
    mounts: BTreeMap<InstanceId, Weak<ProviderAttach>>,
    defined: BTreeMap<String, Arc<dyn ProviderType>>,
    next_instance_id: u64,
}

impl State {
    fn add(&mut self, provider: Arc<dyn FileSystemProvider>) -> InstanceId {
        let instance = InstanceId(self.next_instance_id);
        self.next_instance_id += 1;
        self.instances.insert(instance, provider);
        instance
    }
}

pub struct Vfs {
    registry: BTreeMap<String, Constructor>,
    state: spin::Mutex<State>,
    root: Node,
}

impl Vfs {
    /// The root node of the whole tree (`/`).
    pub fn root(&self) -> Node {
        self.root
    }

    /// Resolves an absolute path, following attachments and symlinks, including on the last component.
    pub fn resolve(&self, path: impl AsRef<str>) -> Result<Node> {
        Ok(self.locate(path)?.node)
    }

    /// Resolves an absolute path without following the last component if it is an attachment
    /// or a symlink. Use it to inspect, edit or remove the redirect itself.
    pub fn resolve_no_follow(&self, path: impl AsRef<str>) -> Result<Node> {
        Ok(self.locate_no_follow(path)?.node)
    }

    /// Like `resolve`, also returning the real path to the node.
    pub fn locate(&self, path: impl AsRef<str>) -> Result<Located> {
        self.locate_with(Cx::new(&Namespace::new(), None), path.as_ref(), true)
    }

    /// Like `resolve_no_follow`, also returning the real path to the node.
    pub fn locate_no_follow(&self, path: impl AsRef<str>) -> Result<Located> {
        self.locate_with(Cx::new(&Namespace::new(), None), path.as_ref(), false)
    }

    /// Like `resolve`, applying the shadowings of `ns` at every step.
    pub fn resolve_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: impl AsRef<str>,
    ) -> Result<Node> {
        Ok(self.locate_in(ns, cred, path)?.node)
    }

    /// Like `resolve_no_follow`, applying the shadowings of `ns` at every step.
    pub fn resolve_no_follow_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: impl AsRef<str>,
    ) -> Result<Node> {
        Ok(self.locate_no_follow_in(ns, cred, path)?.node)
    }

    /// Like `locate`, applying the shadowings of `ns` at every step.
    pub fn locate_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: impl AsRef<str>,
    ) -> Result<Located> {
        self.locate_with(Cx::new(ns, cred), path.as_ref(), true)
    }

    /// Like `locate_no_follow`, applying the shadowings of `ns` at every step.
    pub fn locate_no_follow_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: impl AsRef<str>,
    ) -> Result<Located> {
        self.locate_with(Cx::new(ns, cred), path.as_ref(), false)
    }

    /// The node a namespace rule over `path` must be keyed on: resolved through `ns`,
    /// except that the shadowings of the last node itself are not applied.
    pub fn locate_target_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: impl AsRef<str>,
    ) -> Result<Located> {
        Ok(self
            .route(Cx::new(ns, cred), path.as_ref(), true)?
            .into_target())
    }

    fn locate_with(&self, cx: Cx<'_>, path: &str, follow_last: bool) -> Result<Located> {
        self.route(cx, path, follow_last)?.into_located()
    }

    fn route(&self, cx: Cx<'_>, path: &str, follow_last: bool) -> Result<Route> {
        if !path.starts_with('/') {
            return Err(FileSystemError::InvalidPath);
        }

        // The route records where the lookup came from, so `..` can leave a provider's root
        // and land back in the parent provider without providers knowing about each other.
        let root = self.root;
        let mut route = Route {
            levels: vec![Level {
                node: root,
                candidates: self.expand(cx, &[root])?,
            }],
            names: Vec::new(),
        };
        let mut redirects = 0;
        self.walk_path(cx, &mut route, path, follow_last, &mut redirects)?;

        Ok(route)
    }

    fn walk_path(
        &self,
        cx: Cx<'_>,
        route: &mut Route,
        path: &str,
        follow_last: bool,
        redirects: &mut usize,
    ) -> Result<()> {
        let mut components = path.split('/').filter(|c| !c.is_empty()).peekable();

        while let Some(name) = components.next() {
            let follow = follow_last || components.peek().is_some();

            // As on Linux, only a directory has a `.` and a `..`.
            if matches!(name, "." | "..")
                && let Some(level) = route.levels.last()
                && !matches!(self.stat(level.node)?.kind, NodeData::Directory)
            {
                return Err(FileSystemError::NotADirectory);
            }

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

            match self.lookup(cx, route.candidates(), name, follow, redirects)? {
                Found::Nodes(found) => {
                    let candidates = self.expand(cx, &found)?;
                    route.levels.push(Level {
                        node: found[0],
                        candidates,
                    });
                    route.names.push(name.to_owned());
                }
                Found::Symlink(target) => {
                    Self::count_redirect(redirects)?;
                    // Absolute targets start over from `/`; relative ones from the link's
                    // directory, which is the current top of the route.
                    if target.starts_with('/') {
                        route.to_root();
                    }
                    self.walk_path(cx, route, &target, true, redirects)?;
                }
            }
        }

        Ok(())
    }

    /// Looks `name` up in every one of `dirs`. Fails with the first error if none has it.
    fn lookup(
        &self,
        cx: Cx<'_>,
        dirs: &[Node],
        name: &str,
        follow: bool,
        redirects: &mut usize,
    ) -> Result<Found> {
        let mut found = Vec::new();
        let mut first_err = None;

        for dir in dirs {
            if let Err(err) = self.check(cx.cred, *dir, Credentials::EXEC) {
                first_err.get_or_insert(err);
                continue;
            }
            let provider = self.provider(dir.instance)?;
            let id = match provider.walk(dir.id, name) {
                Ok(id) => id,
                Err(err) => {
                    first_err.get_or_insert(err);
                    continue;
                }
            };
            let node = Node {
                instance: dir.instance,
                id,
            };

            match provider.stat(id)?.kind {
                NodeData::Attachment(_) | NodeData::Symlink { .. }
                    if !follow && found.is_empty() =>
                {
                    return Ok(Found::Nodes(vec![node]));
                }
                NodeData::Attachment(spec) => {
                    Self::count_redirect(redirects)?;
                    let attached = self
                        .get_or_attach(cx, &spec)
                        .and_then(|instance| self.root_of(instance));
                    match attached {
                        Ok(root) => push_unique(&mut found, root),
                        // A broken attachment lower down must not hide what is above it.
                        Err(err) if found.is_empty() => return Err(err),
                        Err(_) => {}
                    }
                }
                NodeData::Symlink { target } if found.is_empty() => {
                    return Ok(Found::Symlink(target));
                }
                NodeData::File { .. } if found.is_empty() => {
                    return Ok(Found::Nodes(vec![node]));
                }
                NodeData::Directory => push_unique(&mut found, node),
                // Files and symlinks under a directory are hidden by it.
                NodeData::File { .. } | NodeData::Symlink { .. } => {}
            }
        }

        if found.is_empty() {
            Err(first_err.unwrap_or(FileSystemError::NotFound))
        } else {
            Ok(Found::Nodes(found))
        }
    }

    /// Applies `ns` to `found`. A rule on the visible node covers the whole union:
    /// its own entry in the rule stands for all of `found`.
    fn expand(&self, cx: Cx<'_>, found: &[Node]) -> Result<Vec<Node>> {
        let visible = found[0];
        let own = [NsSource::Node(visible)];
        let mut nodes = Vec::new();

        for source in cx.ns.sources(&visible).unwrap_or(&own) {
            if *source != own[0] {
                let node = self.source_node(cx, source)?;
                push_unique(&mut nodes, node);
                continue;
            }
            push_unique(&mut nodes, visible);
            for &lower in &found[1..] {
                match cx.ns.sources(&lower) {
                    None => push_unique(&mut nodes, lower),
                    Some(sources) => {
                        for source in sources {
                            let node = self.source_node(cx, source)?;
                            push_unique(&mut nodes, node);
                        }
                    }
                }
            }
        }

        Ok(nodes)
    }

    /// The node behind a source, starting its provider if this is the first use.
    fn source_node(&self, cx: Cx<'_>, source: &NsSource) -> Result<Node> {
        match source {
            NsSource::Node(node) => Ok(*node),
            NsSource::Provider(mount) => {
                let instance = match mount.instance.get() {
                    Some(&instance) => instance,
                    None => {
                        let provider = self.instantiate(cx, &mount.spec)?;
                        let mut state = self.state.lock();
                        match mount.instance.get() {
                            Some(&instance) => {
                                drop(state);
                                let _ = provider.detach();
                                instance
                            }
                            None => {
                                let instance = state.add(provider);
                                state.mounts.insert(instance, Arc::downgrade(mount));
                                *mount.instance.call_once(|| instance)
                            }
                        }
                    }
                };
                self.root_of(instance)
            }
        }
    }

    fn root_of(&self, instance: InstanceId) -> Result<Node> {
        let id = self.provider(instance)?.root()?;
        Ok(Node { instance, id })
    }

    fn count_redirect(redirects: &mut usize) -> Result<()> {
        *redirects += 1;
        if *redirects > MAX_REDIRECTS {
            Err(FileSystemError::TooManyRedirects)
        } else {
            Ok(())
        }
    }

    fn instantiate(&self, cx: Cx<'_>, spec: &AttachSpec) -> Result<Arc<dyn FileSystemProvider>> {
        let Some(&constructor) = self.registry.get(&spec.provider) else {
            let defined = self.state.lock().defined.get(&spec.provider).cloned();
            return defined
                .ok_or(FileSystemError::UnknownProvider)?
                .attach(&spec.args);
        };
        // TODO: trust policy, i.e. whether the attachment's provider may start `spec.provider`.
        if cx.attaching(spec) {
            return Err(FileSystemError::TooManyRedirects);
        }
        let chain = Chain {
            spec,
            next: cx.chain,
        };
        let cx = Cx {
            chain: Some(&chain),
            ..cx
        };
        constructor(&spec.args, Attacher { vfs: self, cx })
    }

    pub fn define(&self, name: &str, provider: Arc<dyn ProviderType>) -> Result<()> {
        let mut state = self.state.lock();
        if self.registry.contains_key(name) || state.defined.contains_key(name) {
            return Err(FileSystemError::AlreadyExists);
        }
        state.defined.insert(name.to_owned(), provider);
        Ok(())
    }

    /// Forgets `name` and its instances: nodes reached through them become stale.
    pub fn undefine(&self, name: &str) -> Vec<Arc<dyn FileSystemProvider>> {
        let mut state = self.state.lock();
        state.defined.remove(name);
        let mut gone: Vec<InstanceId> = Vec::new();
        state.by_spec.retain(|spec, instance| {
            let keep = spec.provider != name;
            if !keep {
                gone.push(*instance);
            }
            keep
        });
        state.mounts.retain(|instance, mount| {
            let keep = mount
                .upgrade()
                .is_none_or(|mount| mount.spec.provider != name);
            if !keep {
                gone.push(*instance);
            }
            keep
        });
        gone.iter()
            .filter_map(|instance| state.instances.remove(instance))
            .collect()
    }

    /// Removes the instances of namespace mounts that no namespace holds anymore.
    /// The caller must call `detach` on each returned provider, outside any lock it holds,
    /// since detaching may wait for a device.
    pub fn release_unused(&self) -> Vec<Arc<dyn FileSystemProvider>> {
        let mut state = self.state.lock();
        let unused: Vec<InstanceId> = state
            .mounts
            .iter()
            .filter(|(_, mount)| mount.strong_count() == 0)
            .map(|(&id, _)| id)
            .collect();
        unused
            .into_iter()
            .filter_map(|id| {
                state.mounts.remove(&id);
                state.instances.remove(&id)
            })
            .collect()
    }

    /// Like `release_unused`, detaching the providers right away.
    pub fn detach_unused(&self) -> Result<()> {
        let mut result = Ok(());
        for provider in self.release_unused() {
            result = result.and(provider.detach());
        }
        result
    }

    /// The shared instance for an attachment's `spec`.
    fn get_or_attach(&self, cx: Cx<'_>, spec: &AttachSpec) -> Result<InstanceId> {
        let shared = self.state.lock().by_spec.get(spec).copied();
        if let Some(instance) = shared {
            return Ok(instance);
        }
        let provider = self.instantiate(cx, spec)?;
        let mut state = self.state.lock();
        if let Some(&instance) = state.by_spec.get(spec) {
            drop(state);
            let _ = provider.detach();
            return Ok(instance);
        }
        let instance = state.add(provider);
        state.by_spec.insert(spec.clone(), instance);
        Ok(instance)
    }

    /// Returns whether `instance` runs the provider type `name`.
    pub fn is_provided_by(&self, instance: InstanceId, name: &str) -> bool {
        let state = self.state.lock();
        let mounted = state.mounts.get(&instance).and_then(Weak::upgrade);
        match mounted {
            Some(mount) => mount.spec.provider == name,
            None => state
                .by_spec
                .iter()
                .any(|(spec, &id)| id == instance && spec.provider == name),
        }
    }

    pub fn provider(&self, instance: InstanceId) -> Result<Arc<dyn FileSystemProvider>> {
        self.state
            .lock()
            .instances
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

    /// Opens `node`, returning the node to do I/O on; see `FileSystemProvider::open`.
    pub fn open(&self, node: Node, flags: u32) -> Result<Node> {
        let id = self.provider(node.instance)?.open(node.id, flags)?;
        Ok(Node { id, ..node })
    }

    /// Closes a node returned by `open`.
    pub fn close(&self, node: Node) -> Result<()> {
        self.provider(node.instance)?.close(node.id)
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
        owner: Owner,
    ) -> Result<Node> {
        let id = self
            .provider(parent.instance)?
            .create(parent.id, name, data, perms, owner)?;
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

    /// `None` is the kernel, which is never refused.
    pub fn check(&self, cred: Option<&Credentials>, node: Node, want: u8) -> Result<()> {
        match cred {
            Some(cred) if !cred.may(&self.stat(node)?, want) => {
                Err(FileSystemError::PermissionDenied)
            }
            _ => Ok(()),
        }
    }

    /// Modes only change by their owner, owners only by sys, and groups also by the owner
    /// into a group they are in. Renames go through `rename`, which checks the parents.
    pub fn check_change(
        &self,
        cred: Option<&Credentials>,
        node: Node,
        changes: &StatChanges,
    ) -> Result<()> {
        let Some(cred) = cred else {
            return Ok(());
        };
        let meta = self.stat(node)?;
        let owner = meta.owner.uid == cred.uid;
        let writable = cred.may(&meta, Credentials::WRITE);
        let sys = cred.uid == Credentials::SYS;
        let allowed = (changes.perms.is_none() || owner)
            && (changes.uid.is_none() || sys)
            && changes
                .gid
                .is_none_or(|gid| sys || (owner && cred.in_group(gid)))
            && changes.name.is_none()
            && (changes.size.is_none() || writable)
            && (changes.modified.is_none() || owner || writable);
        if allowed {
            Ok(())
        } else {
            Err(FileSystemError::PermissionDenied)
        }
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
        if old_parent == new_parent && old_name == new_name {
            return Ok(());
        }
        let provider = self.provider(old_parent.instance)?;
        let renamed = provider.rename(old_parent.id, old_name, new_parent.id, new_name);
        if renamed != Err(FileSystemError::Unsupported) || old_parent != new_parent {
            return renamed;
        }
        // A provider without `rename` may still change a name in place.
        let file = provider.walk(old_parent.id, old_name)?;
        self.set_stat(
            Node {
                instance: old_parent.instance,
                id: file,
            },
            &StatChanges {
                name: Some(new_name.to_string()),
                ..Default::default()
            },
        )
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
        &self,
        path: &Path,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    ) -> Result<Located> {
        self.create_at_in(&Namespace::new(), None, path, data, perms, owner)
    }

    /// Like `create_at`, through `ns`: a union creates in its first member,
    /// and a voided path is `PermissionDenied`.
    pub fn create_at_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: &Path,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    ) -> Result<Located> {
        let (parent, name) = path.split().ok_or(FileSystemError::AlreadyExists)?;
        if let Ok(target) = self.locate_target_in(ns, cred, path) {
            // The name may only exist in a lower member, which creating would hide.
            return Err(if ns.is_voided(&target.node) {
                FileSystemError::PermissionDenied
            } else {
                FileSystemError::AlreadyExists
            });
        }
        let parent = self.locate_in(ns, cred, &parent)?;
        self.check(cred, parent.node, Credentials::WRITE | Credentials::EXEC)?;
        let node = self.create(parent.node, name, data, perms, owner)?;
        Ok(Located {
            node,
            path: parent.path.join(name),
        })
    }

    /// Removes the last component of `path` from its parent. An attachment or symlink there
    /// is removed itself, not what it points to. Removing `/` is `InvalidPath`.
    pub fn remove_at(&self, path: &Path) -> Result<()> {
        self.remove_at_in(&Namespace::new(), None, path)
    }

    /// Like `remove_at`, through `ns`: removes from the union member that holds the name.
    /// A voided path is `NotFound`; a shadowed one is `PermissionDenied`, since removing
    /// would hit the hidden original instead of what the path shows.
    pub fn remove_at_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: &Path,
    ) -> Result<()> {
        let (parent, name) = path.split().ok_or(FileSystemError::InvalidPath)?;
        // A dangling symlink or broken attachment fails here, but can still be removed.
        if let Ok(target) = self.locate_target_in(ns, cred, path) {
            match ns.sources(&target.node) {
                None => {}
                Some([]) => return Err(FileSystemError::NotFound),
                Some([NsSource::Node(node)]) if *node == target.node => {}
                Some(_) => return Err(FileSystemError::PermissionDenied),
            }
        }
        let dirs = self
            .route(Cx::new(ns, cred), parent.as_ref(), true)?
            .candidates()
            .to_vec();
        for dir in &dirs {
            if self.provider(dir.instance)?.walk(dir.id, name).is_ok() {
                self.check(cred, *dir, Credentials::WRITE | Credentials::EXEC)?;
                return self.remove(*dir, name);
            }
        }
        Err(FileSystemError::NotFound)
    }

    /// Every entry of the directory at `path`, through `ns`: a union lists each member's
    /// entries, the first of each name winning, and voided entries are hidden.
    pub fn read_dir_in(
        &self,
        ns: &Namespace,
        cred: Option<&Credentials>,
        path: impl AsRef<str>,
    ) -> Result<Vec<DirEntry>> {
        let dirs = self
            .route(Cx::new(ns, cred), path.as_ref(), true)?
            .candidates()
            .to_vec();
        if dirs.is_empty() {
            return Err(FileSystemError::NotFound);
        }
        let mut seen = BTreeSet::new();
        let mut entries = Vec::new();
        for (i, dir) in dirs.into_iter().enumerate() {
            match self.check(cred, dir, Credentials::READ) {
                Ok(()) => {}
                Err(err) if i == 0 => return Err(err),
                Err(_) => continue,
            }
            let listed = match self.read_dir_all(dir) {
                Ok(listed) => listed,
                // A file lower in the union has nothing to add to the listing.
                Err(FileSystemError::NotADirectory) if i > 0 => continue,
                Err(err) => return Err(err),
            };
            for entry in listed {
                if seen.insert(entry.name.clone())
                    && !self.is_voided(Cx::new(ns, cred), dir.instance, &entry)
                {
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }

    /// Whether `ns` voids `entry`, looked up as walking would: attachments by their root.
    fn is_voided(&self, cx: Cx<'_>, instance: InstanceId, entry: &DirEntry) -> bool {
        let mut node = Node {
            instance,
            id: entry.node,
        };
        if entry.kind == NodeKind::Attachment {
            let root = self.stat(node).and_then(|meta| match meta.kind {
                NodeData::Attachment(spec) => {
                    let instance = self.get_or_attach(cx, &spec)?;
                    self.root_of(instance)
                }
                _ => Err(FileSystemError::Stale),
            });
            match root {
                Ok(root) => node = root,
                Err(_) => return false,
            }
        }
        cx.ns.is_voided(&node)
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static DETACHED: AtomicUsize = AtomicUsize::new(0);

    /// A provider with only an empty root directory.
    struct Empty;

    impl FileSystemProvider for Empty {
        fn attach<A: Attaching>(_: &str, _: A) -> Result<Self> {
            Ok(Empty)
        }
        fn root(&self) -> Result<NodeId> {
            Ok(NodeId(0))
        }
        fn walk(&self, _: NodeId, _: &str) -> Result<NodeId> {
            Err(FileSystemError::NotFound)
        }
        fn stat(&self, _: NodeId) -> Result<Metadata> {
            Ok(Metadata {
                kind: NodeData::Directory,
                perms: Permissions::all(),
                owner: Owner::default(),
                modified: None,
                generation: 0,
            })
        }
        fn read(&self, _: NodeId, _: u64, _: &mut [u8]) -> Result<usize> {
            Err(FileSystemError::IsADirectory)
        }
        fn read_dir(&self, _: NodeId, _: u64, _: &mut Vec<DirEntry>) -> Result<Option<u64>> {
            Ok(None)
        }
        fn detach(&self) -> Result<()> {
            DETACHED.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct Tree;

    fn backed(args: &str) -> NodeData {
        NodeData::Attachment(AttachSpec {
            provider: "backed".into(),
            args: args.into(),
        })
    }

    impl FileSystemProvider for Tree {
        fn attach<A: Attaching>(_: &str, _: A) -> Result<Self> {
            Ok(Tree)
        }
        fn root(&self) -> Result<NodeId> {
            Ok(NodeId(0))
        }
        fn walk(&self, _: NodeId, name: &str) -> Result<NodeId> {
            match name {
                "db" => Ok(NodeId(1)),
                "keys" => Ok(NodeId(2)),
                "loop" => Ok(NodeId(3)),
                _ => Err(FileSystemError::NotFound),
            }
        }
        fn stat(&self, node: NodeId) -> Result<Metadata> {
            let kind = match node.0 {
                0 => NodeData::Directory,
                1 => NodeData::File { size: Some(0) },
                2 => backed("/db"),
                _ => backed("/loop/db"),
            };
            Ok(Metadata {
                kind,
                perms: Permissions::all(),
                owner: Owner::default(),
                modified: None,
                generation: 0,
            })
        }
        fn read(&self, _: NodeId, _: u64, _: &mut [u8]) -> Result<usize> {
            Ok(0)
        }
        fn read_dir(&self, _: NodeId, _: u64, _: &mut Vec<DirEntry>) -> Result<Option<u64>> {
            Ok(None)
        }
    }

    struct Backed;

    impl FileSystemProvider for Backed {
        fn attach<A: Attaching>(args: &str, mut attaching: A) -> Result<Self> {
            let (provider, node) = attaching.node(args)?;
            match provider.stat(node)?.kind {
                NodeData::File { .. } => Ok(Backed),
                _ => Err(FileSystemError::InvalidArgument),
            }
        }
        fn root(&self) -> Result<NodeId> {
            Ok(NodeId(0))
        }
        fn walk(&self, _: NodeId, _: &str) -> Result<NodeId> {
            Err(FileSystemError::NotFound)
        }
        fn stat(&self, _: NodeId) -> Result<Metadata> {
            Ok(Metadata {
                kind: NodeData::Directory,
                perms: Permissions::all(),
                owner: Owner::default(),
                modified: None,
                generation: 0,
            })
        }
        fn read(&self, _: NodeId, _: u64, _: &mut [u8]) -> Result<usize> {
            Err(FileSystemError::IsADirectory)
        }
        fn read_dir(&self, _: NodeId, _: u64, _: &mut Vec<DirEntry>) -> Result<Option<u64>> {
            Ok(None)
        }
    }

    #[test]
    fn attach_reaches_files_but_not_itself() {
        let mut builder = VfsBuilder::new();
        builder.register::<Tree>("tree");
        builder.register::<Backed>("backed");
        let vfs = builder
            .build(AttachSpec {
                provider: "tree".into(),
                args: String::new(),
            })
            .unwrap();

        assert!(vfs.resolve("/keys").is_ok());
        assert_eq!(
            vfs.resolve("/loop").err(),
            Some(FileSystemError::TooManyRedirects)
        );
    }

    struct Owned;

    impl FileSystemProvider for Owned {
        fn attach<A: Attaching>(_: &str, _: A) -> Result<Self> {
            Ok(Owned)
        }
        fn root(&self) -> Result<NodeId> {
            Ok(NodeId(0))
        }
        fn walk(&self, _: NodeId, name: &str) -> Result<NodeId> {
            match name {
                "f" => Ok(NodeId(1)),
                _ => Err(FileSystemError::NotFound),
            }
        }
        fn stat(&self, node: NodeId) -> Result<Metadata> {
            let (kind, perms) = match node.0 {
                0 => (NodeData::Directory, 0o750),
                _ => (NodeData::File { size: Some(0) }, 0o640),
            };
            Ok(Metadata {
                kind,
                perms: Permissions::from_octal(perms),
                owner: Owner { uid: 0, gid: 10 },
                modified: None,
                generation: 0,
            })
        }
        fn read(&self, _: NodeId, _: u64, _: &mut [u8]) -> Result<usize> {
            Ok(0)
        }
        fn read_dir(&self, _: NodeId, _: u64, _: &mut Vec<DirEntry>) -> Result<Option<u64>> {
            Ok(None)
        }
    }

    #[test]
    fn modes_decide_who_gets_in() {
        let mut builder = VfsBuilder::new();
        builder.register::<Owned>("owned");
        let vfs = builder
            .build(AttachSpec {
                provider: "owned".into(),
                args: String::new(),
            })
            .unwrap();
        let ns = Namespace::new();
        let user = |uid, gid, groups: &[u32]| Credentials {
            uid,
            gid,
            groups: groups.to_vec(),
        };
        let (sys, member, other) = (user(0, 0, &[]), user(5, 5, &[10]), user(6, 6, &[]));
        let denied = Err(FileSystemError::PermissionDenied);

        let f = vfs.resolve_in(&ns, Some(&member), "/f").unwrap();
        assert!(vfs.check(Some(&member), f, Credentials::READ).is_ok());
        assert_eq!(vfs.check(Some(&member), f, Credentials::WRITE), denied);
        assert!(vfs.check(Some(&sys), f, Credentials::WRITE).is_ok());
        assert!(vfs.check(None, f, Credentials::EXEC).is_ok());

        assert_eq!(vfs.resolve_in(&ns, Some(&other), "/f").err(), denied.err());
        assert_eq!(vfs.read_dir_in(&ns, Some(&other), "/").err(), denied.err());
        let path = Path::new("/g").unwrap();
        let created = vfs.create_at_in(
            &ns,
            Some(&member),
            &path,
            NodeData::Directory,
            Permissions::all(),
            member.owner(),
        );
        assert_eq!(created.err(), denied.err());

        let chmod = StatChanges {
            perms: Some(Permissions::all()),
            ..Default::default()
        };
        assert_eq!(vfs.check_change(Some(&member), f, &chmod), denied);
        assert!(vfs.check_change(Some(&sys), f, &chmod).is_ok());

        let chown = |uid, gid| StatChanges {
            uid,
            gid,
            ..Default::default()
        };
        assert_eq!(
            vfs.check_change(Some(&member), f, &chown(Some(5), None)),
            denied
        );
        assert!(
            vfs.check_change(Some(&sys), f, &chown(Some(5), Some(5)))
                .is_ok()
        );
        assert!(
            vfs.check_change(Some(&sys), f, &chown(None, Some(0)))
                .is_ok()
        );
        assert_eq!(
            vfs.check_change(Some(&sys), f, &chown(None, Some(7))),
            Ok(())
        );
    }

    struct Served;

    impl ProviderType for Served {
        fn attach(&self, _: &str) -> Result<Arc<dyn FileSystemProvider>> {
            Ok(Arc::new(Empty))
        }
    }

    #[test]
    fn defined_providers_go_away_with_their_nodes() {
        let mut builder = VfsBuilder::new();
        builder.register::<Tree>("tree");
        let vfs = builder
            .build(AttachSpec {
                provider: "tree".into(),
                args: String::new(),
            })
            .unwrap();
        let spec = AttachSpec {
            provider: "served".into(),
            args: String::new(),
        };
        let attached = |vfs: &Vfs| vfs.get_or_attach(Cx::new(&Namespace::new(), None), &spec);

        assert_eq!(attached(&vfs).err(), Some(FileSystemError::UnknownProvider));
        vfs.define("served", Arc::new(Served)).unwrap();
        assert_eq!(
            vfs.define("tree", Arc::new(Served)),
            Err(FileSystemError::AlreadyExists)
        );
        let instance = attached(&vfs).unwrap();
        assert!(vfs.provider(instance).is_ok());

        assert_eq!(vfs.undefine("served").len(), 1);
        assert_eq!(vfs.provider(instance).err(), Some(FileSystemError::Stale));
        assert_eq!(attached(&vfs).err(), Some(FileSystemError::UnknownProvider));
    }

    #[test]
    fn unused_mounts_are_detached() {
        let mut builder = VfsBuilder::new();
        builder.register::<Empty>("empty");
        let spec = |args: &str| AttachSpec {
            provider: "empty".into(),
            args: args.into(),
        };
        let vfs = builder.build(spec("root")).unwrap();

        let mut ns = Namespace::new();
        let target = vfs.locate_target_in(&ns, None, "/").unwrap();
        ns.insert_provider(&target, spec("mnt"), crate::NsOrdering::Before);
        vfs.resolve_in(&ns, None, "/").unwrap();
        let shared = ns.clone();

        // A namespace still holds the mount.
        let path = Path::new("/").unwrap();
        assert!(ns.detach(&path, None));
        assert!(vfs.release_unused().is_empty());

        drop(shared);
        vfs.detach_unused().unwrap();
        assert_eq!(DETACHED.load(Ordering::SeqCst), 1);
        assert!(vfs.release_unused().is_empty());
    }

    /// Hands out a new node on every open, like a `clone` file.
    #[derive(Default)]
    struct Cloning {
        next: core::sync::atomic::AtomicU64,
        closed: Arc<spin::Mutex<Vec<u64>>>,
    }

    impl FileSystemProvider for Cloning {
        fn attach<A: Attaching>(_: &str, _: A) -> Result<Self> {
            Ok(Self::default())
        }
        fn root(&self) -> Result<NodeId> {
            Ok(NodeId(0))
        }
        fn walk(&self, _: NodeId, _: &str) -> Result<NodeId> {
            Err(FileSystemError::NotFound)
        }
        fn stat(&self, _: NodeId) -> Result<Metadata> {
            Err(FileSystemError::Unsupported)
        }
        fn read(&self, _: NodeId, _: u64, _: &mut [u8]) -> Result<usize> {
            Ok(0)
        }
        fn read_dir(&self, _: NodeId, _: u64, _: &mut Vec<DirEntry>) -> Result<Option<u64>> {
            Ok(None)
        }
        fn open(&self, _: NodeId, _: u32) -> Result<NodeId> {
            let next = self
                .next
                .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            Ok(NodeId(next + 1))
        }
        fn close(&self, node: NodeId) -> Result<()> {
            self.closed.lock().push(node.0);
            Ok(())
        }
    }

    #[test]
    fn open_picks_the_node_that_close_gets_back() {
        let mut builder = VfsBuilder::new();
        builder.register::<Cloning>("cloning");
        let vfs = builder
            .build(AttachSpec {
                provider: "cloning".to_string(),
                args: String::new(),
            })
            .unwrap();
        let first = vfs.open(vfs.root(), fsp::OPEN_READ).unwrap();
        let second = vfs.open(vfs.root(), fsp::OPEN_READ).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.instance, vfs.root().instance);
        vfs.close(first).unwrap();
        vfs.close(second).unwrap();
    }
}
