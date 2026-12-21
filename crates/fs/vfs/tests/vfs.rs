// SPDX-License-Identifier: MPL-2.0

//! VFS tests against dummy providers. Run with `cargo test -p vfs`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use fsp::{
    AttachSpec, Attaching, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData,
    NodeId, NodeKind, Owner, Permissions, PermissionsBits, Result, StatChanges,
};
use vfs::{Namespace, NsOrdering, NsSource, Path, RuleSource, Vfs, VfsBuilder};

// ---------------------------------------------------------------------------
// Dummy providers
// ---------------------------------------------------------------------------

const ALL: PermissionsBits = PermissionsBits {
    read: true,
    write: true,
    execute: true,
};
const PERMS: Permissions = Permissions {
    owner: ALL,
    group: ALL,
    other: ALL,
};
const OWNER: Owner = Owner { uid: 0, gid: 0 };

/// One line of a test tree. Paths are relative to the provider's root.
enum Entry {
    Dir(&'static str),
    File(&'static str, &'static str),
    Link(&'static str, &'static str),
    /// Path, provider name, provider args.
    Attach(&'static str, &'static str, &'static str),
}

use Entry::*;

/// `TreeFs` instances are built from a named layout: the attachment args pick the layout.
fn layout(name: &str) -> Option<&'static [Entry]> {
    Some(match name {
        "root" => &[
            Dir("a"),
            File("a/x", "hello"),
            Dir("a/b"),
            Link("a/up", "../top"),
            File("top", "top-level"),
            Attach("mnt", "tree", "child"),
            Attach("mnt2", "tree", "child"),
            Attach("other", "tree", "other"),
            Attach("self", "tree", "root"),
            Link("abs", "/a/x"),
            Link("rel", "a/x"),
            Link("loop", "/loop"),
            Attach("nowhere", "missing", ""),
            Attach("broken", "broken", ""),
            Attach("min", "minimal", ""),
            Dir("big"),
            File("big/0", ""),
            File("big/1", ""),
            File("big/2", ""),
            Dir("big/3"),
            Link("big/4", "/top"),
        ],
        "child" => &[
            File("inside", "child-data"),
            Dir("d"),
            Link("escape", "/top"),
        ],
        "writable" => &[Dir("u1"), Dir("u2"), File("u1/x", ""), File("u2/y", "")],
        "other" => &[File("inside", "other-data")],
        _ => return None,
    })
}

enum TreeData {
    Dir(BTreeMap<String, usize>),
    File(Vec<u8>),
    Link(String),
    Attach(AttachSpec),
}

/// Writable in-memory tree. Node IDs are indices into `nodes`; root is 0.
/// `read_dir` returns at most `PAGE` entries per call to exercise cursors.
struct TreeFs {
    nodes: Mutex<Vec<TreeData>>,
}

impl TreeFs {
    const PAGE: usize = 2;

    fn insert(nodes: &mut Vec<TreeData>, path: &str, data: TreeData) {
        let (parent_path, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mut parent = 0;
        for component in parent_path.split('/').filter(|c| !c.is_empty()) {
            let TreeData::Dir(children) = &nodes[parent] else {
                panic!("bad layout: {path}")
            };
            parent = children[component];
        }
        let id = nodes.len();
        nodes.push(data);
        let TreeData::Dir(children) = &mut nodes[parent] else {
            panic!("bad layout: {path}")
        };
        children.insert(name.to_string(), id);
    }
}

fn kind_of(data: &TreeData) -> NodeKind {
    match data {
        TreeData::Dir(_) => NodeKind::Directory,
        TreeData::File(_) => NodeKind::File,
        TreeData::Link(_) => NodeKind::Symlink,
        TreeData::Attach(_) => NodeKind::Attachment,
    }
}

impl FileSystemProvider for TreeFs {
    fn attach<A: Attaching>(args: &str, _: A) -> Result<Self> {
        let entries = layout(args).ok_or(FileSystemError::NotFound)?;
        let mut nodes = vec![TreeData::Dir(BTreeMap::new())];
        for entry in entries {
            let (path, data) = match *entry {
                Dir(p) => (p, TreeData::Dir(BTreeMap::new())),
                File(p, content) => (p, TreeData::File(content.as_bytes().to_vec())),
                Link(p, target) => (p, TreeData::Link(target.to_string())),
                Attach(p, provider, args) => (
                    p,
                    TreeData::Attach(AttachSpec {
                        provider: provider.into(),
                        args: args.into(),
                    }),
                ),
            };
            Self::insert(&mut nodes, path, data);
        }
        Ok(Self {
            nodes: Mutex::new(nodes),
        })
    }

    fn root(&self) -> Result<NodeId> {
        Ok(NodeId(0))
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        let nodes = self.nodes.lock().unwrap();
        match nodes.get(node.0 as usize).ok_or(FileSystemError::Stale)? {
            TreeData::Dir(children) => children
                .get(name)
                .map(|&id| NodeId(id as u64))
                .ok_or(FileSystemError::NotFound),
            _ => Err(FileSystemError::NotADirectory),
        }
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let nodes = self.nodes.lock().unwrap();
        let kind = match nodes.get(node.0 as usize).ok_or(FileSystemError::Stale)? {
            TreeData::Dir(_) => NodeData::Directory,
            TreeData::File(content) => NodeData::File {
                size: Some(content.len() as u64),
            },
            TreeData::Link(target) => NodeData::Symlink {
                target: target.clone(),
            },
            TreeData::Attach(spec) => NodeData::Attachment(spec.clone()),
        };
        Ok(Metadata {
            kind,
            perms: PERMS,
            modified: None,
            generation: 0,
            owner: OWNER,
        })
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let nodes = self.nodes.lock().unwrap();
        let TreeData::File(content) = nodes.get(node.0 as usize).ok_or(FileSystemError::Stale)?
        else {
            return Err(FileSystemError::IsADirectory);
        };
        let start = (offset as usize).min(content.len());
        let n = buf.len().min(content.len() - start);
        buf[..n].copy_from_slice(&content[start..start + n]);
        Ok(n)
    }

    fn read_dir(&self, node: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        let nodes = self.nodes.lock().unwrap();
        let TreeData::Dir(children) = nodes.get(node.0 as usize).ok_or(FileSystemError::Stale)?
        else {
            return Err(FileSystemError::NotADirectory);
        };
        let start = cursor as usize;
        for (name, &id) in children.iter().skip(start).take(Self::PAGE) {
            out.push(DirEntry {
                name: name.clone(),
                node: NodeId(id as u64),
                kind: kind_of(&nodes[id]),
            });
        }
        let next = start + Self::PAGE;
        Ok((next < children.len()).then_some(next as u64))
    }

    fn write(&self, node: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        let mut nodes = self.nodes.lock().unwrap();
        let TreeData::File(content) = nodes
            .get_mut(node.0 as usize)
            .ok_or(FileSystemError::Stale)?
        else {
            return Err(FileSystemError::IsADirectory);
        };
        let end = offset as usize + buf.len();
        if content.len() < end {
            content.resize(end, 0);
        }
        content[offset as usize..end].copy_from_slice(buf);
        Ok(buf.len())
    }

    fn create(
        &self,
        parent: NodeId,
        name: &str,
        data: NodeData,
        _perms: Permissions,
        _owner: Owner,
    ) -> Result<NodeId> {
        let mut nodes = self.nodes.lock().unwrap();
        let id = nodes.len();
        let TreeData::Dir(children) = nodes
            .get_mut(parent.0 as usize)
            .ok_or(FileSystemError::Stale)?
        else {
            return Err(FileSystemError::NotADirectory);
        };
        if children.contains_key(name) {
            return Err(FileSystemError::InvalidArgument);
        }
        children.insert(name.to_string(), id);
        nodes.push(match data {
            NodeData::Directory => TreeData::Dir(BTreeMap::new()),
            NodeData::File { .. } => TreeData::File(Vec::new()),
            NodeData::Symlink { target } => TreeData::Link(target),
            NodeData::Attachment(spec) => TreeData::Attach(spec),
        });
        Ok(NodeId(id as u64))
    }

    fn remove(&self, parent: NodeId, name: &str) -> Result<()> {
        let mut nodes = self.nodes.lock().unwrap();
        let TreeData::Dir(children) = nodes
            .get_mut(parent.0 as usize)
            .ok_or(FileSystemError::Stale)?
        else {
            return Err(FileSystemError::NotADirectory);
        };
        children
            .remove(name)
            .map(|_| ())
            .ok_or(FileSystemError::NotFound)
    }
}

/// Implements only the required methods: an empty, read-only root directory.
struct MinimalFs;

impl FileSystemProvider for MinimalFs {
    fn attach<A: Attaching>(_args: &str, _: A) -> Result<Self> {
        Ok(MinimalFs)
    }
    fn root(&self) -> Result<NodeId> {
        Ok(NodeId(0))
    }
    fn walk(&self, _node: NodeId, _name: &str) -> Result<NodeId> {
        Err(FileSystemError::NotFound)
    }
    fn stat(&self, _node: NodeId) -> Result<Metadata> {
        Ok(Metadata {
            kind: NodeData::Directory,
            perms: PERMS,
            modified: None,
            generation: 0,
            owner: OWNER,
        })
    }
    fn read(&self, _node: NodeId, _offset: u64, _buf: &mut [u8]) -> Result<usize> {
        Err(FileSystemError::IsADirectory)
    }
    fn read_dir(
        &self,
        _node: NodeId,
        _cursor: u64,
        _out: &mut Vec<DirEntry>,
    ) -> Result<Option<u64>> {
        Ok(None)
    }
}

/// Its constructor always fails.
struct BrokenFs;

impl FileSystemProvider for BrokenFs {
    fn attach<A: Attaching>(_args: &str, _: A) -> Result<Self> {
        Err(FileSystemError::IoError)
    }
    fn root(&self) -> Result<NodeId> {
        unreachable!()
    }
    fn walk(&self, _: NodeId, _: &str) -> Result<NodeId> {
        unreachable!()
    }
    fn stat(&self, _: NodeId) -> Result<Metadata> {
        unreachable!()
    }
    fn read(&self, _: NodeId, _: u64, _: &mut [u8]) -> Result<usize> {
        unreachable!()
    }
    fn read_dir(&self, _: NodeId, _: u64, _: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        unreachable!()
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn spec(provider: &str, args: &str) -> AttachSpec {
    AttachSpec {
        provider: provider.into(),
        args: args.into(),
    }
}

fn builder() -> VfsBuilder {
    let mut builder = VfsBuilder::new();
    builder
        .register::<TreeFs>("tree")
        .register::<MinimalFs>("minimal")
        .register::<BrokenFs>("broken");
    builder
}

fn vfs() -> Vfs {
    builder().build(spec("tree", "root")).expect("root builds")
}

fn read_to_string(vfs: &mut Vfs, path: &str) -> String {
    let node = vfs.resolve(path).expect(path);
    let mut buf = [0u8; 64];
    let n = vfs.read(node, 0, &mut buf).expect(path);
    String::from_utf8(buf[..n].to_vec()).unwrap()
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

#[test]
fn build_fails_for_unregistered_root_provider() {
    assert_eq!(
        builder().build(spec("missing", "")).err(),
        Some(FileSystemError::UnknownProvider)
    );
}

#[test]
fn build_propagates_root_constructor_error() {
    assert_eq!(
        builder().build(spec("broken", "")).err(),
        Some(FileSystemError::IoError)
    );
    assert_eq!(
        builder().build(spec("tree", "no-such-layout")).err(),
        Some(FileSystemError::NotFound)
    );
}

// ---------------------------------------------------------------------------
// Path resolution
// ---------------------------------------------------------------------------

#[test]
fn slash_resolves_to_root() {
    let mut vfs = vfs();
    assert_eq!(vfs.resolve("/").unwrap(), vfs.root());
    assert_eq!(vfs.resolve("///").unwrap(), vfs.root());
}

#[test]
fn relative_paths_are_rejected() {
    let mut vfs = vfs();
    assert_eq!(vfs.resolve("a/x").err(), Some(FileSystemError::InvalidPath));
    assert_eq!(vfs.resolve("").err(), Some(FileSystemError::InvalidPath));
}

#[test]
fn resolves_nested_file() {
    let mut vfs = vfs();
    assert_eq!(read_to_string(&mut vfs, "/a/x"), "hello");
    assert_eq!(read_to_string(&mut vfs, "//a//x/"), "hello");
}

#[test]
fn missing_component_is_not_found() {
    let mut vfs = vfs();
    assert_eq!(
        vfs.resolve("/a/nope").err(),
        Some(FileSystemError::NotFound)
    );
    assert_eq!(
        vfs.resolve("/nope/x").err(),
        Some(FileSystemError::NotFound)
    );
}

#[test]
fn walking_through_a_file_is_not_a_directory() {
    let mut vfs = vfs();
    assert_eq!(
        vfs.resolve("/a/x/y").err(),
        Some(FileSystemError::NotADirectory)
    );
}

#[test]
fn dot_and_dotdot() {
    let mut vfs = vfs();
    let a = vfs.resolve("/a").unwrap();
    assert_eq!(vfs.resolve("/a/.").unwrap(), a);
    assert_eq!(vfs.resolve("/a/b/..").unwrap(), a);
    assert_eq!(vfs.resolve("/a/b/../../a").unwrap(), a);
}

#[test]
fn dotdot_at_root_stays_at_root() {
    let mut vfs = vfs();
    assert_eq!(vfs.resolve("/..").unwrap(), vfs.root());
    assert_eq!(vfs.resolve("/../../a/..").unwrap(), vfs.root());
}

// ---------------------------------------------------------------------------
// Attachments
// ---------------------------------------------------------------------------

#[test]
fn attachment_enters_new_instance_at_its_root() {
    let mut vfs = vfs();
    let mnt = vfs.resolve("/mnt").unwrap();
    assert_ne!(mnt.instance, vfs.root().instance);
    assert_eq!(mnt.id, NodeId(0));
    assert_eq!(vfs.stat(mnt).unwrap().kind, NodeData::Directory);
    assert_eq!(read_to_string(&mut vfs, "/mnt/inside"), "child-data");
}

#[test]
fn dotdot_leaves_attachment_back_to_parent_provider() {
    let mut vfs = vfs();
    assert_eq!(vfs.resolve("/mnt/..").unwrap(), vfs.root());
    assert_eq!(read_to_string(&mut vfs, "/mnt/d/../../top"), "top-level");
}

#[test]
fn same_spec_shares_one_instance() {
    let mut vfs = vfs();
    let mnt = vfs.resolve("/mnt").unwrap();
    let mnt2 = vfs.resolve("/mnt2").unwrap();
    assert_eq!(mnt, mnt2);
    // Writes through one attachment are visible through the other.
    let file = vfs.resolve("/mnt/inside").unwrap();
    vfs.write(file, 0, b"CHILD").unwrap();
    assert_eq!(read_to_string(&mut vfs, "/mnt2/inside"), "CHILD-data");
}

#[test]
fn different_args_create_different_instances() {
    let mut vfs = vfs();
    let mnt = vfs.resolve("/mnt").unwrap();
    let other = vfs.resolve("/other").unwrap();
    assert_ne!(mnt.instance, other.instance);
    assert_eq!(read_to_string(&mut vfs, "/other/inside"), "other-data");
}

#[test]
fn attachment_with_root_spec_lands_on_root_instance() {
    let mut vfs = vfs();
    // `/self` is Attach("tree", "root"): the same spec the root was built from.
    assert_eq!(vfs.resolve("/self").unwrap(), vfs.root());
    assert_eq!(read_to_string(&mut vfs, "/self/self/a/x"), "hello");
}

#[test]
fn no_follow_returns_the_attachment_node_itself() {
    let mut vfs = vfs();
    let node = vfs.resolve_no_follow("/mnt").unwrap();
    assert_eq!(node.instance, vfs.root().instance);
    assert_eq!(
        vfs.stat(node).unwrap().kind,
        NodeData::Attachment(spec("tree", "child"))
    );
    // Only the last component is not followed.
    assert_eq!(
        vfs.resolve_no_follow("/mnt/inside").unwrap(),
        vfs.resolve("/mnt/inside").unwrap()
    );
}

#[test]
fn attachment_to_unregistered_provider_fails() {
    let mut vfs = vfs();
    assert_eq!(
        vfs.resolve("/nowhere").err(),
        Some(FileSystemError::UnknownProvider)
    );
    // The node itself is still reachable, so it can be inspected or removed.
    assert!(vfs.resolve_no_follow("/nowhere").is_ok());
}

#[test]
fn failing_constructor_is_reported_and_not_cached() {
    let mut vfs = vfs();
    assert_eq!(vfs.resolve("/broken").err(), Some(FileSystemError::IoError));
    assert_eq!(vfs.resolve("/broken").err(), Some(FileSystemError::IoError));
}

// ---------------------------------------------------------------------------
// Symlinks
// ---------------------------------------------------------------------------

#[test]
fn absolute_and_relative_symlinks() {
    let mut vfs = vfs();
    let x = vfs.resolve("/a/x").unwrap();
    assert_eq!(vfs.resolve("/abs").unwrap(), x);
    assert_eq!(vfs.resolve("/rel").unwrap(), x);
    assert_eq!(read_to_string(&mut vfs, "/a/up"), "top-level");
}

#[test]
fn symlink_inside_attachment_can_escape_to_root() {
    let mut vfs = vfs();
    assert_eq!(read_to_string(&mut vfs, "/mnt/escape"), "top-level");
}

#[test]
fn no_follow_returns_the_symlink_itself() {
    let mut vfs = vfs();
    let link = vfs.resolve_no_follow("/abs").unwrap();
    assert_eq!(
        vfs.stat(link).unwrap().kind,
        NodeData::Symlink {
            target: "/a/x".into()
        }
    );
}

#[test]
fn symlink_loop_is_cut_off() {
    let mut vfs = vfs();
    assert_eq!(
        vfs.resolve("/loop").err(),
        Some(FileSystemError::TooManyRedirects)
    );
}

// ---------------------------------------------------------------------------
// Node operations
// ---------------------------------------------------------------------------

#[test]
fn read_dir_all_follows_cursor_across_pages() {
    let mut vfs = vfs();
    let big = vfs.resolve("/big").unwrap();
    let entries = vfs.read_dir_all(big).unwrap();
    let summary: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(
        summary,
        [
            ("0", NodeKind::File),
            ("1", NodeKind::File),
            ("2", NodeKind::File),
            ("3", NodeKind::Directory),
            ("4", NodeKind::Symlink),
        ]
    );
}

#[test]
fn read_dir_lists_attachments_as_attachments() {
    let vfs = vfs();
    let entries = vfs.read_dir_all(vfs.root()).unwrap();
    let mnt = entries.iter().find(|e| e.name == "mnt").unwrap();
    assert_eq!(mnt.kind, NodeKind::Attachment);
}

#[test]
fn read_at_offset_and_past_end() {
    let mut vfs = vfs();
    let x = vfs.resolve("/a/x").unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(vfs.read(x, 2, &mut buf).unwrap(), 3);
    assert_eq!(&buf[..3], b"llo");
    assert_eq!(vfs.read(x, 100, &mut buf).unwrap(), 0);
}

#[test]
fn write_is_forwarded_and_extends_file() {
    let mut vfs = vfs();
    let x = vfs.resolve("/a/x").unwrap();
    assert_eq!(vfs.write(x, 5, b", world").unwrap(), 7);
    assert_eq!(read_to_string(&mut vfs, "/a/x"), "hello, world");
    assert_eq!(vfs.stat(x).unwrap().kind, NodeData::File { size: Some(12) });
}

#[test]
fn unimplemented_methods_default_to_unsupported() {
    let mut vfs = vfs();
    let min = vfs.resolve("/min").unwrap();
    let changes = StatChanges {
        perms: None,
        uid: None,
        gid: None,
        size: Some(0),
        modified: None,
        name: None,
    };
    assert_eq!(
        vfs.write(min, 0, b"x").err(),
        Some(FileSystemError::Unsupported)
    );
    assert_eq!(
        vfs.create(min, "f", NodeData::File { size: None }, PERMS, OWNER)
            .err(),
        Some(FileSystemError::Unsupported)
    );
    assert_eq!(
        vfs.remove(min, "f").err(),
        Some(FileSystemError::Unsupported)
    );
    assert_eq!(
        vfs.set_stat(min, &changes).err(),
        Some(FileSystemError::Unsupported)
    );
    assert_eq!(vfs.read_dir_all(min).unwrap(), []);
}

// ---------------------------------------------------------------------------
// Namespaces
// ---------------------------------------------------------------------------

/// Builds a namespace from `(ordering, target, source)` rules, resolving each against the previous ones.
fn ns(vfs: &mut Vfs, rules: &[(NsOrdering, &str, &str)]) -> Namespace {
    let mut ns = Namespace::new();
    for &(ordering, target, source) in rules {
        let target = vfs.locate_target_in(&ns, None, target).expect(target);
        let source = vfs.locate_in(&ns, None, source).expect(source);
        ns.insert(
            &target,
            NsSource::Node(source.node),
            RuleSource::Node(source.path),
            ordering,
        );
    }
    ns
}

fn read_in(vfs: &mut Vfs, ns: &Namespace, path: &str) -> String {
    let node = vfs.locate_in(ns, None, path).expect(path).node;
    String::from_utf8(vfs.read_to_end(node).unwrap()).unwrap()
}

#[test]
fn ns_replace_shadows_directory_and_keeps_path() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Replace, "/mnt", "/other")]);
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/inside"), "other-data");
    assert_eq!(
        vfs.locate_in(&ns, None, "/mnt/d").err(),
        Some(FileSystemError::NotFound)
    );
    assert_eq!(
        vfs.locate_in(&ns, None, "/mnt/inside")
            .unwrap()
            .path
            .to_string(),
        "/mnt/inside"
    );
}

#[test]
fn ns_replace_shadows_file() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Replace, "/top", "/a/x")]);
    assert_eq!(read_in(&mut vfs, &ns, "/top"), "hello");
}

#[test]
fn ns_after_tries_original_first() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::After, "/mnt", "/other")]);
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/inside"), "child-data");
}

#[test]
fn ns_before_tries_source_first_and_falls_back() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Before, "/mnt", "/other")]);
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/inside"), "other-data");
    assert!(vfs.locate_in(&ns, None, "/mnt/d").is_ok());
}

#[test]
fn ns_union_falls_back_to_later_members() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::After, "/mnt", "/a")]);
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/inside"), "child-data");
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/x"), "hello");
}

#[test]
fn ns_rules_compound() {
    let mut vfs = vfs();
    let ns = ns(
        &mut vfs,
        &[
            (NsOrdering::Replace, "/mnt", "/other"),
            (NsOrdering::After, "/mnt", "/a"),
        ],
    );
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/inside"), "other-data");
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/x"), "hello");
    assert!(vfs.locate_in(&ns, None, "/mnt/d").is_err());
}

#[test]
fn ns_void_hides_path() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Void, "/mnt", "/mnt")]);
    assert_eq!(
        vfs.locate_in(&ns, None, "/mnt").err(),
        Some(FileSystemError::NotFound)
    );
    assert_eq!(
        vfs.locate_in(&ns, None, "/mnt/inside").err(),
        Some(FileSystemError::NotFound)
    );
    assert!(vfs.locate_in(&ns, None, "/mnt2/inside").is_err());
}

#[test]
fn ns_dotdot_leaves_shadowed_directory() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Replace, "/mnt", "/other")]);
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/../top"), "top-level");
}

#[test]
fn ns_applies_through_symlinks() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Replace, "/a/x", "/top")]);
    assert_eq!(read_in(&mut vfs, &ns, "/abs"), "top-level");
}

#[test]
fn ns_void_can_be_replaced_again() {
    let mut vfs = vfs();
    let ns = ns(
        &mut vfs,
        &[
            (NsOrdering::Void, "/mnt", "/mnt"),
            (NsOrdering::Replace, "/mnt", "/other"),
        ],
    );
    assert_eq!(read_in(&mut vfs, &ns, "/mnt/inside"), "other-data");
}

#[test]
fn ns_void_cannot_be_left_with_dotdot() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Void, "/mnt", "/mnt")]);
    assert_eq!(
        vfs.locate_in(&ns, None, "/mnt/../top").err(),
        Some(FileSystemError::NotFound)
    );
}

fn names(entries: Vec<DirEntry>) -> Vec<String> {
    entries.into_iter().map(|e| e.name).collect()
}

fn file() -> NodeData {
    NodeData::File { size: None }
}

#[test]
fn ns_read_dir_merges_union_first_name_wins() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::After, "/mnt", "/other")]);
    // `inside` exists in both; only one is listed.
    let mut listed = names(vfs.read_dir_in(&ns, None, "/mnt").unwrap());
    listed.sort();
    assert_eq!(listed, ["d", "escape", "inside"]);
}

#[test]
fn ns_read_dir_hides_voided_entries() {
    let mut vfs = vfs();
    let ns = ns(
        &mut vfs,
        &[
            (NsOrdering::Void, "/mnt", "/mnt"),
            (NsOrdering::Void, "/top", "/top"),
        ],
    );
    let listed = names(vfs.read_dir_in(&ns, None, "/").unwrap());
    assert!(!listed.contains(&"mnt".into()));
    assert!(!listed.contains(&"top".into()));
    // Same instance as /mnt, but its own attachment node: still visible.
    assert!(listed.contains(&"a".into()));
    assert_eq!(
        vfs.read_dir_in(&ns, None, "/mnt").err(),
        Some(FileSystemError::NotFound)
    );
}

#[test]
fn ns_create_in_voided_path_is_denied() {
    let mut vfs = vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Void, "/top", "/top")]);
    let path = Path::new("/top").unwrap();
    assert_eq!(
        vfs.create_at_in(&ns, None, &path, file(), PERMS, OWNER)
            .err(),
        Some(FileSystemError::PermissionDenied)
    );
}

/// A writable tree: `/u1/x` and `/u2/y`.
fn ram_vfs() -> Vfs {
    builder()
        .build(spec("tree", "writable"))
        .expect("writable tree builds")
}

#[test]
fn ns_create_goes_to_first_union_member() {
    let mut vfs = ram_vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::Before, "/u1", "/u2")]);
    vfs.create_at_in(
        &ns,
        None,
        &Path::new("/u1/new").unwrap(),
        file(),
        PERMS,
        OWNER,
    )
    .unwrap();
    assert!(vfs.resolve("/u2/new").is_ok());
    assert!(vfs.resolve("/u1/new").is_err());
}

#[test]
fn ns_remove_finds_name_in_later_union_member() {
    let mut vfs = ram_vfs();
    let ns = ns(&mut vfs, &[(NsOrdering::After, "/u1", "/u2")]);
    vfs.remove_at_in(&ns, None, &Path::new("/u1/y").unwrap())
        .unwrap();
    assert!(vfs.resolve("/u2/y").is_err());
    assert!(vfs.resolve("/u1/x").is_ok());
}

#[test]
fn ns_remove_refuses_shadowed_and_hides_voided() {
    let mut vfs = vfs();
    let ns = ns(
        &mut vfs,
        &[
            (NsOrdering::Replace, "/top", "/a/x"),
            (NsOrdering::Void, "/rel", "/rel"),
        ],
    );
    assert_eq!(
        vfs.remove_at_in(&ns, None, &Path::new("/top").unwrap())
            .err(),
        Some(FileSystemError::PermissionDenied)
    );
    assert!(vfs.resolve("/top").is_ok());
    assert!(vfs.resolve("/a/x").is_ok());
}
