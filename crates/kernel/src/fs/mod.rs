// SPDX-License-Identifier: MPL-2.0

//! Kernel-side owner of the global VFS. The filesystem logic lives in the `plane9-fs` crate.

pub use plane9_fs::*;

use alloc::string::String;
use plane9_fs::providers::ramfs::RamFsProvider;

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
