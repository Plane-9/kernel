// SPDX-License-Identifier: MPL-2.0

//! Kernel-side owner of the global VFS. The filesystem logic lives in the `plane9-fs` crate.

mod file;
pub mod providers;

pub use file::*;

pub use plane9_fs::*;

use alloc::{string::String, vec::Vec};
use plane9_fs::{providers::ramfs::RamFsProvider};

use crate::fs::providers::dev::DeviceProvider;

static VFS: spin::Once<spin::Mutex<Vfs>> = spin::Once::new();

/// The provider mounted at `/` until there is a disk provider.
fn root_spec() -> AttachSpec {
    AttachSpec { provider: String::from("ramfs"), args: String::from("root") }
}

/// Registers the built-in providers and attaches the root. Needs the heap.
/// Calling it again does nothing.
pub fn init() -> Result<()> {
    let mut builder = VfsBuilder::new();
    builder.register::<RamFsProvider>("ramfs");
    builder.register::<DeviceProvider>("dev");
    init_with(builder, root_spec())
}

/// Like `init`, with a caller-chosen registry and root.
pub fn init_with(builder: VfsBuilder, root: AttachSpec) -> Result<()> {
    if VFS.is_completed() {
        return Ok(());
    }
    let vfs = builder.build(root)?;
    VFS.call_once(|| spin::Mutex::new(vfs));
    Ok(())
}

/// Runs `f` with the VFS locked.
pub fn with_vfs<R>(f: impl FnOnce(&mut Vfs) -> R) -> R {
    f(&mut VFS.get().expect("fs::init was not called").lock())
}

// ---------------------------------------------------------------------------
// Path-based API. Each function locks the VFS once, so compound operations
// (like `write_all`'s create + truncate + write) are not interleaved with others.
// ---------------------------------------------------------------------------

/// Default permissions for new files: rw-r--r--.
pub const FILE_PERMS: u16 = 0o644;
/// Default permissions for new directories: rwxr-xr-x.
pub const DIR_PERMS: u16 = 0o755;

/// The node at `path`, following symlinks and attachments.
pub fn resolve(path: &Path) -> Result<Node> {
    with_vfs(|vfs| vfs.resolve(path))
}

/// The node at `path` and the real path to it.
pub fn locate(path: &Path) -> Result<Located> {
    with_vfs(|vfs| vfs.locate(path))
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
    with_vfs(|vfs| {
        let node = vfs.resolve(path)?;
        vfs.stat(node)
    })
}

/// Metadata of the symlink or attachment itself when `path` ends in one.
pub fn stat_no_follow(path: &Path) -> Result<Metadata> {
    with_vfs(|vfs| {
        let node = vfs.resolve_no_follow(path)?;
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
    with_vfs(|vfs| {
        let node = vfs.resolve(path)?;
        vfs.read_dir_all(node)
    })
}

/// Reads up to `buf.len()` bytes at `offset`. Returns 0 at the end of the file.
pub fn read(path: &Path, offset: u64, buf: &mut [u8]) -> Result<usize> {
    with_vfs(|vfs| {
        let node = vfs.resolve(path)?;
        vfs.read(node, offset, buf)
    })
}

/// The whole file.
pub fn read_to_end(path: &Path) -> Result<Vec<u8>> {
    with_vfs(|vfs| {
        let node = vfs.resolve(path)?;
        vfs.read_to_end(node)
    })
}

/// The whole file as text. Not UTF-8 is `InvalidData`.
pub fn read_to_string(path: &Path) -> Result<String> {
    String::from_utf8(read_to_end(path)?).map_err(|_| FileSystemError::InvalidData)
}

/// Writes `buf` at `offset` in an existing file. Returns how many bytes were written.
pub fn write(path: &Path, offset: u64, buf: &[u8]) -> Result<usize> {
    with_vfs(|vfs| {
        let node = vfs.resolve(path)?;
        vfs.write(node, offset, buf)
    })
}

/// Replaces the file's contents with `data`, creating the file if it does not exist (`>`).
pub fn write_all(path: &Path, data: &[u8]) -> Result<()> {
    with_vfs(|vfs| {
        let node = open_or_create(vfs, path)?;
        if vfs.stat(node)?.size().is_some() {
            vfs.set_stat(node, &StatChanges { size: Some(0), ..Default::default() })?;
        }
        vfs.write_all(node, 0, data)
    })
}

/// Appends `data` to the file, creating it if it does not exist (`>>`).
pub fn append(path: &Path, data: &[u8]) -> Result<()> {
    with_vfs(|vfs| {
        let node = open_or_create(vfs, path)?;
        let end = vfs.stat(node)?.size().unwrap_or(0);
        vfs.write_all(node, end, data)
    })
}

fn open_or_create(vfs: &mut Vfs, path: &Path) -> Result<Node> {
    match vfs.resolve(path) {
        Ok(node) => Ok(node),
        Err(FileSystemError::NotFound) => {
            let perms = Permissions::from_octal(FILE_PERMS);
            Ok(vfs.create_at(path, NodeData::File { size: None }, perms)?.node)
        }
        Err(err) => Err(err),
    }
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
    create(path, NodeData::Symlink { target: String::from(target) }, FILE_PERMS)
}

/// Creates an attachment node at `path`: walking into it enters the provider from `spec`.
pub fn attach(path: &Path, spec: AttachSpec) -> Result<Located> {
    create(path, NodeData::Attachment(spec), DIR_PERMS)
}

/// Creates any kind of node with explicit permissions.
pub fn create(path: &Path, data: NodeData, perms: u16) -> Result<Located> {
    with_vfs(|vfs| vfs.create_at(path, data, Permissions::from_octal(perms)))
}

/// Removes the file, empty directory, symlink or attachment at `path`
pub fn remove(path: &Path) -> Result<()> {
    with_vfs(|vfs| vfs.remove_at(path))
}

/// Applies `changes` to what `path` points to.
pub fn set_stat(path: &Path, changes: &StatChanges) -> Result<()> {
    with_vfs(|vfs| {
        let node = vfs.resolve(path)?;
        vfs.set_stat(node, changes)
    })
}

/// Shrinks or grows (with zeros) the file to `size` bytes.
pub fn truncate(path: &Path, size: u64) -> Result<()> {
    set_stat(path, &StatChanges { size: Some(size), ..no_changes() })
}

/// Renames the last component of `path`, staying in the same directory.
pub fn rename(path: &Path, new_name: &str) -> Result<()> {
    with_vfs(|vfs| {
        let node = vfs.resolve_no_follow(path)?;
        vfs.set_stat(node, &StatChanges { name: Some(String::from(new_name)), ..no_changes() })
    })
}

pub fn set_perms(path: &Path, perms: u16) -> Result<()> {
    set_stat(path, &StatChanges { perms: Some(Permissions::from_octal(perms)), ..no_changes() })
}

fn no_changes() -> StatChanges {
    StatChanges { perms: None, size: None, modified: None, name: None }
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
