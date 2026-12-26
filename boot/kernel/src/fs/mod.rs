// SPDX-License-Identifier: MPL-2.0

//! Kernel-side owner of the global VFS. The filesystem logic lives in the `plane9-fs` crate.

mod file;
mod pipe;
pub mod poll;
pub mod providers;
mod server;

pub use file::*;

use alloc::{format, string::String, sync::Arc, vec::Vec};
use fsp::{
    AttachSpec, Credentials, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData,
    Owner, Permissions, Result, StatChanges,
};
use ramfs::{Clock, RamFsProvider};
use vfs::{Located, Namespace, Node, Path, Vfs, VfsBuilder};

use crate::{
    fs::providers::{
        adm::AdmProvider, dev::DevProvider, ext4::Ext4Provider, keys::KeysProvider,
        proc::ProcProvider,
    },
    task,
};

static VFS: spin::Once<Vfs> = spin::Once::new();

/// The provider mounted at `/` until there is a disk provider.
fn root_spec() -> AttachSpec {
    AttachSpec {
        provider: String::from("ramfs"),
        args: String::from("root"),
    }
}

struct SystemClock;

impl Clock for SystemClock {
    fn now() -> Option<u64> {
        u64::try_from(time::stamp().unix_nanos() / 1_000_000_000).ok()
    }
}

/// Registers the built-in providers and attaches the root. Needs the heap.
/// Calling it again does nothing.
pub fn init() -> Result<()> {
    let mut builder = VfsBuilder::new();
    builder.register::<RamFsProvider<SystemClock>>("ramfs");
    builder.register::<DevProvider>("dev");
    builder.register::<ProcProvider>("proc");
    builder.register::<Ext4Provider>("ext4");
    builder.register::<KeysProvider>("keys");
    builder.register::<AdmProvider>("adm");
    init_with(builder, root_spec())
}

/// Like `init`, with a caller-chosen registry and root.
pub fn init_with(builder: VfsBuilder, root: AttachSpec) -> Result<()> {
    if VFS.is_completed() {
        return Ok(());
    }
    let vfs = builder.build(root)?;
    VFS.call_once(|| vfs);
    Ok(())
}

pub fn with_vfs<R>(f: impl FnOnce(&Vfs) -> R) -> R {
    f(VFS.get().expect("fs::init was not called"))
}

/// Like `with_vfs`, also passing a snapshot of the current task's namespace;
/// before `task::init` the namespace is empty.
pub fn with_ns<R>(f: impl FnOnce(&Vfs, &Namespace, Option<&Credentials>) -> R) -> R {
    let empty = Namespace::new();
    let ns = task::try_namespace();
    let cred = task::try_credentials();
    with_vfs(|vfs| f(vfs, ns.as_deref().unwrap_or(&empty), cred.as_deref()))
}

/// Who new nodes belong to: the current process, or sys before there is one.
pub fn owner() -> Owner {
    task::try_credentials().map_or(Owner::default(), |cred| cred.owner())
}

/// Detaches the provider instances no namespace uses anymore.
pub fn release_unused() {
    let unused = with_vfs(|vfs| vfs.release_unused());
    for provider in unused {
        if let Err(e) = provider.detach() {
            kerror!("detaching a provider failed: {:?}", e);
        }
    }
}

pub fn provider_of(node: Node) -> Result<Arc<dyn FileSystemProvider>> {
    with_vfs(|vfs| vfs.provider(node.instance))
}

// ---------------------------------------------------------------------------
// Path-based API.
// ---------------------------------------------------------------------------

/// Default permissions for new files: rw-r--r--.
pub const FILE_PERMS: u16 = 0o644;
/// Default permissions for new directories: rwxr-xr-x.
pub const DIR_PERMS: u16 = 0o755;
/// Permissions of symlinks: rwxrwxrwx, as on Linux, where they are never checked.
pub const SYMLINK_PERMS: u16 = 0o777;

/// The node at `path`, following symlinks and attachments.
pub fn resolve(path: &Path) -> Result<Node> {
    with_ns(|vfs, ns, cred| vfs.resolve_in(ns, cred, path))
}

fn resolve_for(path: &Path, want: u8) -> Result<Node> {
    with_ns(|vfs, ns, cred| {
        let node = vfs.resolve_in(ns, cred, path)?;
        vfs.check(cred, node, want)?;
        Ok(node)
    })
}

/// The node at `path` and the real path to it.
pub fn locate(path: &Path) -> Result<Located> {
    let path = if path.starts_with(&Path::root()) {
        path.clone()
    } else {
        let curr = task::cwd();
        curr.join(path.as_str())
    };

    with_ns(|vfs, ns, cred| vfs.locate_in(ns, cred, path))
}

pub fn locate_target(ns: &Namespace, path: &Path) -> Result<Located> {
    let path = if path.starts_with(&Path::root()) {
        path.clone()
    } else {
        task::cwd().join(path.as_str())
    };

    with_ns(|vfs, _, cred| vfs.locate_target_in(ns, cred, path))
}

/// The real path: symlinks replaced by their targets, `..` applied to the real parent.
pub fn canonicalize(path: &Path) -> Result<Path> {
    Ok(locate(path)?.path)
}

pub fn exists(path: &Path) -> bool {
    resolve(path).is_ok()
}

/// Metadata of what `path` points to, following symlinks and attachments.
pub fn stat(path: &Path) -> Result<Metadata> {
    with_ns(|vfs, ns, cred| {
        let node = vfs.resolve_in(ns, cred, path)?;
        vfs.stat(node)
    })
}

pub fn stat_for(node: Node) -> Result<Metadata> {
    with_vfs(|vfs| vfs.stat(node))
}

/// Metadata of the symlink or attachment itself when `path` ends in one.
pub fn stat_no_follow(path: &Path) -> Result<Metadata> {
    with_ns(|vfs, ns, cred| {
        let node = vfs.resolve_no_follow_in(ns, cred, path)?;
        vfs.stat(node)
    })
}

pub fn is_dir(path: &Path) -> bool {
    stat(path).is_ok_and(|meta| meta.is_dir())
}

pub fn is_file(path: &Path) -> bool {
    stat(path).is_ok_and(|meta| meta.is_file())
}

/// Every entry of the directory at `path`, sorted as the provider returns them.
pub fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
    with_ns(|vfs, ns, cred| vfs.read_dir_in(ns, cred, path))
}

/// Reads up to `buf.len()` bytes at `offset`. Returns 0 at the end of the file.
pub fn read(path: &Path, offset: u64, buf: &mut [u8]) -> Result<usize> {
    let node = resolve_for(path, Credentials::READ)?;
    provider_of(node)?.read(node.id, offset, buf)
}

/// The least and the most that `read_whole` asks for at a time.
const MIN_CHUNK: usize = 4 * 1024;
const MAX_CHUNK: usize = 64 * 1024;

/// Calls `read` with a position and a buffer until it returns 0, and returns all it read.
/// `size` is how much to expect, if known.
///
/// Fails with `OutOfBounds` past `max` bytes, and with `NoSpace` if there is no memory.
pub fn read_whole(
    size: Option<u64>,
    max: usize,
    mut read: impl FnMut(u64, &mut [u8]) -> Result<usize>,
) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    if let Some(size) = size {
        // With room for the read that finds the end. The size may be wrong, so this may fail.
        let expected = usize::try_from(size).map_or(max, |size| size.min(max));
        let _ = data.try_reserve_exact(expected.saturating_add(MIN_CHUNK));
    }
    loop {
        let start = data.len();
        data.try_reserve(MIN_CHUNK)
            .map_err(|_| FileSystemError::NoSpace)?;
        let chunk = (data.capacity() - start).min(MAX_CHUNK);
        data.resize(start + chunk, 0);
        let n = read(start as u64, &mut data[start..])?.min(chunk);
        data.truncate(start + n);
        if n == 0 {
            return Ok(data);
        }
        if data.len() > max {
            return Err(FileSystemError::OutOfBounds);
        }
    }
}

/// The whole file.
pub fn read_to_end(path: &Path) -> Result<Vec<u8>> {
    File::open(path)?.read_to_end()
}

/// The whole file as text. Not UTF-8 is `InvalidData`.
pub fn read_to_string(path: &Path) -> Result<String> {
    String::from_utf8(read_to_end(path)?).map_err(|_| FileSystemError::InvalidData)
}

/// Writes `buf` at `offset` in an existing file. Returns how many bytes were written.
pub fn write(path: &Path, offset: u64, buf: &[u8]) -> Result<usize> {
    let node = resolve_for(path, Credentials::WRITE)?;
    provider_of(node)?.write(node.id, offset, buf)
}

/// Replaces the file's contents with `data`, creating the file if it does not exist (`>`).
pub fn write_all(path: &Path, data: &[u8]) -> Result<()> {
    File::create(path)?.write_all(data)
}

/// Appends `data` to the file, creating it if it does not exist (`>>`).
pub fn append(path: &Path, data: &[u8]) -> Result<()> {
    File::options()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(data)
}

/// Creates an empty file. Fails with `AlreadyExists` if anything is at `path`.
pub fn create_file(path: &Path) -> Result<Located> {
    create(path, NodeData::File { size: None }, FILE_PERMS)
}

/// Creates a directory. The parent must exist.
pub fn create_dir(path: &Path) -> Result<Located> {
    create(path, NodeData::Directory, DIR_PERMS)
}

/// Creates a symlink at `path` pointing to `target` (absolute, or relative to `path`'s directory).
pub fn create_symlink(path: &Path, target: &str) -> Result<Located> {
    create(
        path,
        NodeData::Symlink {
            target: String::from(target),
        },
        SYMLINK_PERMS,
    )
}

/// Creates an attachment node at `path`: walking into it enters the provider from `spec`.
pub fn attach(path: &Path, spec: AttachSpec) -> Result<Located> {
    create(path, NodeData::Attachment(spec), DIR_PERMS)
}

/// Creates any kind of node with explicit permissions.
pub fn create(path: &Path, data: NodeData, perms: u16) -> Result<Located> {
    with_ns(|vfs, ns, cred| {
        vfs.create_at_in(
            ns,
            cred,
            path,
            data,
            Permissions::from_octal(perms),
            owner(),
        )
    })
}

/// Removes the file, empty directory, symlink or attachment at `path`
pub fn remove(path: &Path) -> Result<()> {
    with_ns(|vfs, ns, cred| vfs.remove_at_in(ns, cred, path))
}

/// Applies `changes` to what `path` points to.
pub fn set_stat(path: &Path, changes: &StatChanges) -> Result<()> {
    with_ns(|vfs, ns, cred| {
        let node = vfs.resolve_in(ns, cred, path)?;
        vfs.check_change(cred, node, changes)?;
        vfs.set_stat(node, changes)
    })
}

/// Shrinks or grows (with zeros) the file to `size` bytes.
pub fn truncate(path: &Path, size: u64) -> Result<()> {
    set_stat(
        path,
        &StatChanges {
            size: Some(size),
            ..Default::default()
        },
    )
}

/// Renames a path into another. Fails with `CrossFsp` if the two paths are on different providers.
pub fn rename(old_path: &Path, new_path: &Path) -> Result<()> {
    with_ns(|vfs, ns, cred| {
        let old_parent = old_path.parent().ok_or(FileSystemError::InvalidPath)?;
        let old_parent = vfs.resolve_in(ns, cred, old_parent)?;
        let old_name = old_path.file_name().ok_or(FileSystemError::InvalidPath)?;
        let new_parent = new_path.parent().ok_or(FileSystemError::InvalidPath)?;
        let new_parent = vfs.resolve_in(ns, cred, new_parent)?;
        let new_name = new_path.file_name().ok_or(FileSystemError::InvalidPath)?;
        for parent in [old_parent, new_parent] {
            vfs.check(cred, parent, Credentials::WRITE | Credentials::EXEC)?;
        }

        vfs.rename(old_parent, old_name, new_parent, new_name)
    })
}

/// A path given by user code, ready for the functions above.
pub struct UserPath {
    /// The real directory holding the last component, joined with that component,
    /// which is not followed if it is a symlink.
    pub path: Path,
    /// The text ended in `/`, `.` or `..`, so it can only name a directory.
    pub dir_only: bool,
    /// The text ended in `.` or `..`, which cannot be removed or renamed.
    pub dot: bool,
}

/// Resolves `text` as Linux does: relative to the working directory, with `..`
/// applied to the directory actually reached, not to the text.
pub fn user_path(text: &str) -> Result<UserPath> {
    if text.is_empty() {
        return Err(FileSystemError::NotFound);
    }
    let full = if text.starts_with('/') {
        String::from(text)
    } else {
        format!("{}/{}", task::cwd(), text)
    };

    let trimmed = full.trim_end_matches('/');
    let (parent, name) = trimmed.rsplit_once('/').unwrap_or(("", ""));
    let dot = matches!(name, "." | "..");
    let dir_only = dot || text.ends_with('/');

    let locate = |path: &str| with_ns(|vfs, ns, cred| vfs.locate_in(ns, cred, path));
    let path = if name.is_empty() {
        Path::root()
    } else if dot {
        locate(trimmed)?.path
    } else {
        let parent = locate(if parent.is_empty() { "/" } else { parent })?;
        if !stat_for(parent.node)?.is_dir() {
            return Err(FileSystemError::NotADirectory);
        }
        parent.path.join(name)
    };

    Ok(UserPath {
        path,
        dir_only,
        dot,
    })
}

/// Fails unless the file at `path` may be executed.
pub fn check_executable(path: &Path) -> Result<()> {
    with_ns(|vfs, ns, cred| {
        let node = vfs.resolve_in(ns, cred, path)?;
        if vfs.stat(node)?.is_dir() {
            return Err(FileSystemError::PermissionDenied);
        }
        vfs.check(cred, node, Credentials::EXEC)
    })
}

/// The real path of the directory at the absolute `path`, if it may be entered.
pub fn enter_dir(path: &str) -> Result<Path> {
    with_ns(|vfs, ns, cred| {
        let located = vfs.locate_in(ns, cred, path)?;
        if !vfs.stat(located.node)?.is_dir() {
            return Err(FileSystemError::NotADirectory);
        }
        vfs.check(cred, located.node, Credentials::EXEC)?;
        Ok(located.path)
    })
}

pub fn absolute(path: &str) -> Result<Path> {
    if path.starts_with("/") {
        Ok(Path::new(path)?)
    } else {
        let cwd = task::cwd();
        Ok(cwd.join(path))
    }
}

/// Filesystem queries as methods on `Path`, like `std::path::Path`:
/// `path.exists()`, `path.is_dir()`, `path.stat()`.
pub trait PathExt {
    fn exists(&self) -> bool;
    fn is_dir(&self) -> bool;
    fn is_file(&self) -> bool;
    fn stat(&self) -> Result<Metadata>;
    fn read_dir(&self) -> Result<Vec<DirEntry>>;
    fn canonicalize(&self) -> Result<Path>;
}

impl PathExt for Path {
    fn exists(&self) -> bool {
        exists(self)
    }
    fn is_dir(&self) -> bool {
        is_dir(self)
    }
    fn is_file(&self) -> bool {
        is_file(self)
    }
    fn stat(&self) -> Result<Metadata> {
        stat(self)
    }
    fn read_dir(&self) -> Result<Vec<DirEntry>> {
        read_dir(self)
    }
    fn canonicalize(&self) -> Result<Path> {
        canonicalize(self)
    }
}
