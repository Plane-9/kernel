// SPDX-License-Identifier: MPL-2.0

use fsp::{
    AttachSpec, FileSystemError, FileSystemProvider, NodeData, NodeId, NodeKind, Owner,
    Permissions, StatChanges, Unattached,
};
use ramfs::{Clock, RamFsProvider};
use vfs::{Vfs, VfsBuilder};

const FILE: NodeData = NodeData::File { size: None };
const DIR: NodeData = NodeData::Directory;
const OWNER: Owner = Owner { uid: 0, gid: 0 };

fn perms() -> Permissions {
    Permissions::all()
}

fn ramfs() -> (RamFsProvider, NodeId) {
    let fs = RamFsProvider::attach("", Unattached).unwrap();
    let root = fs.root().unwrap();
    (fs, root)
}

fn changes() -> StatChanges {
    StatChanges::default()
}

fn read_all(fs: &RamFsProvider, node: NodeId) -> Vec<u8> {
    let mut buf = [0u8; 64];
    let n = fs.read(node, 0, &mut buf).unwrap();
    buf[..n].to_vec()
}

fn names(fs: &RamFsProvider, dir: NodeId) -> Vec<(String, NodeKind)> {
    let mut out = Vec::new();
    assert_eq!(fs.read_dir(dir, 0, &mut out).unwrap(), None);
    out.into_iter().map(|e| (e.name, e.kind)).collect()
}

fn spec(provider: &str, args: &str) -> AttachSpec {
    AttachSpec {
        provider: provider.into(),
        args: args.into(),
    }
}

fn vfs() -> Vfs {
    let mut builder = VfsBuilder::new();
    builder.register::<RamFsProvider>("ramfs");
    builder.build(spec("ramfs", "root")).unwrap()
}

// ---------------------------------------------------------------------------
// Provider on its own
// ---------------------------------------------------------------------------

#[test]
fn starts_with_an_empty_root_directory() {
    let (fs, root) = ramfs();
    assert_eq!(fs.stat(root).unwrap().kind, DIR);
    assert!(names(&fs, root).is_empty());
}

#[test]
fn create_write_read() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    assert_eq!(fs.walk(root, "f").unwrap(), f);
    assert_eq!(fs.write(f, 0, b"hello").unwrap(), 5);
    assert_eq!(read_all(&fs, f), b"hello");
    assert_eq!(fs.stat(f).unwrap().kind, NodeData::File { size: Some(5) });
}

#[test]
fn create_file_with_initial_size_is_zero_filled() {
    let (fs, root) = ramfs();
    let f = fs
        .create(root, "f", NodeData::File { size: Some(3) }, perms(), OWNER)
        .unwrap();
    assert_eq!(read_all(&fs, f), [0, 0, 0]);
}

#[test]
fn read_at_offset_and_past_end() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.write(f, 0, b"hello").unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(fs.read(f, 3, &mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"lo");
    assert_eq!(fs.read(f, 5, &mut buf).unwrap(), 0);
    assert_eq!(fs.read(f, u64::MAX, &mut buf).unwrap(), 0);
}

#[test]
fn write_past_end_fills_gap_with_zeros() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.write(f, 0, b"ab").unwrap();
    fs.write(f, 4, b"cd").unwrap();
    assert_eq!(read_all(&fs, f), b"ab\0\0cd");
}

#[test]
fn overwrite_in_the_middle_keeps_length() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.write(f, 0, b"hello").unwrap();
    fs.write(f, 1, b"EL").unwrap();
    assert_eq!(read_all(&fs, f), b"hELlo");
}

#[test]
fn write_with_overflowing_offset_is_no_space() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    assert_eq!(
        fs.write(f, u64::MAX - 1, b"abcd").err(),
        Some(FileSystemError::NoSpace)
    );
    assert_eq!(read_all(&fs, f), b"");
}

#[test]
fn duplicate_name_is_rejected_and_keeps_original() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.write(f, 0, b"original").unwrap();
    assert_eq!(
        fs.create(root, "f", DIR, perms(), OWNER).err(),
        Some(FileSystemError::AlreadyExists)
    );
    assert_eq!(fs.walk(root, "f").unwrap(), f);
    assert_eq!(read_all(&fs, f), b"original");
}

#[test]
fn invalid_names_are_rejected() {
    let (fs, root) = ramfs();
    for name in ["", ".", "..", "a/b", "/"] {
        assert_eq!(
            fs.create(root, name, FILE, perms(), OWNER).err(),
            Some(FileSystemError::InvalidPath),
            "{name:?}"
        );
    }
}

#[test]
fn directory_only_operations_on_a_file() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    assert_eq!(fs.walk(f, "x").err(), Some(FileSystemError::NotADirectory));
    assert_eq!(
        fs.create(f, "x", FILE, perms(), OWNER).err(),
        Some(FileSystemError::NotADirectory)
    );
    assert_eq!(
        fs.remove(f, "x").err(),
        Some(FileSystemError::NotADirectory)
    );
    assert_eq!(
        fs.read_dir(f, 0, &mut Vec::new()).err(),
        Some(FileSystemError::NotADirectory)
    );
}

#[test]
fn file_only_operations_on_a_directory() {
    let (fs, root) = ramfs();
    assert_eq!(
        fs.read(root, 0, &mut [0; 4]).err(),
        Some(FileSystemError::IsADirectory)
    );
    assert_eq!(
        fs.write(root, 0, b"x").err(),
        Some(FileSystemError::IsADirectory)
    );
}

#[test]
fn walk_missing_name_is_not_found() {
    let (fs, root) = ramfs();
    assert_eq!(fs.walk(root, "nope").err(), Some(FileSystemError::NotFound));
}

#[test]
fn read_dir_is_sorted_and_carries_kinds() {
    let (fs, root) = ramfs();
    fs.create(root, "b", DIR, perms(), OWNER).unwrap();
    fs.create(root, "a", FILE, perms(), OWNER).unwrap();
    fs.create(
        root,
        "c",
        NodeData::Symlink {
            target: "/a".into(),
        },
        perms(),
        OWNER,
    )
    .unwrap();
    fs.create(
        root,
        "d",
        NodeData::Attachment(spec("ramfs", "x")),
        perms(),
        OWNER,
    )
    .unwrap();
    assert_eq!(
        names(&fs, root),
        [
            ("a".into(), NodeKind::File),
            ("b".into(), NodeKind::Directory),
            ("c".into(), NodeKind::Symlink),
            ("d".into(), NodeKind::Attachment),
        ]
    );
}

#[test]
fn read_dir_cursor_skips_and_ends() {
    let (fs, root) = ramfs();
    for name in ["a", "b", "c"] {
        fs.create(root, name, FILE, perms(), OWNER).unwrap();
    }
    let mut out = Vec::new();
    assert_eq!(fs.read_dir(root, 2, &mut out).unwrap(), None);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].name, "c");
    // A cursor past the end must end the listing, not loop forever.
    out.clear();
    assert_eq!(fs.read_dir(root, 10, &mut out).unwrap(), None);
    assert!(out.is_empty());
}

#[test]
fn removed_node_becomes_stale() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.remove(root, "f").unwrap();
    assert_eq!(fs.walk(root, "f").err(), Some(FileSystemError::NotFound));
    assert_eq!(fs.stat(f).err(), Some(FileSystemError::Stale));
    assert_eq!(
        fs.read(f, 0, &mut [0; 1]).err(),
        Some(FileSystemError::Stale)
    );
}

#[test]
fn ids_are_not_reused_after_remove() {
    let (fs, root) = ramfs();
    let old = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.remove(root, "f").unwrap();
    let new = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    assert_ne!(old, new);
    assert_eq!(fs.stat(old).err(), Some(FileSystemError::Stale));
}

#[test]
fn non_empty_directory_cannot_be_removed() {
    let (fs, root) = ramfs();
    let d = fs.create(root, "d", DIR, perms(), OWNER).unwrap();
    fs.create(d, "f", FILE, perms(), OWNER).unwrap();
    assert_eq!(fs.remove(root, "d").err(), Some(FileSystemError::NotEmpty));
    fs.remove(d, "f").unwrap();
    fs.remove(root, "d").unwrap();
    assert_eq!(fs.remove(root, "d").err(), Some(FileSystemError::NotFound));
}

#[test]
fn set_stat_resizes_files() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.write(f, 0, b"hello").unwrap();
    fs.set_stat(
        f,
        &StatChanges {
            size: Some(2),
            ..changes()
        },
    )
    .unwrap();
    assert_eq!(read_all(&fs, f), b"he");
    fs.set_stat(
        f,
        &StatChanges {
            size: Some(4),
            ..changes()
        },
    )
    .unwrap();
    assert_eq!(read_all(&fs, f), b"he\0\0");
}

#[test]
fn set_stat_size_on_non_file() {
    let (fs, root) = ramfs();
    let link = fs
        .create(
            root,
            "l",
            NodeData::Symlink { target: "/".into() },
            perms(),
            OWNER,
        )
        .unwrap();
    let size = StatChanges {
        size: Some(0),
        ..changes()
    };
    assert_eq!(
        fs.set_stat(root, &size).err(),
        Some(FileSystemError::IsADirectory)
    );
    assert_eq!(
        fs.set_stat(link, &size).err(),
        Some(FileSystemError::Unsupported)
    );
}

#[test]
fn set_stat_perms_and_modified() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    let ro = Permissions::read_only();
    fs.set_stat(
        f,
        &StatChanges {
            perms: Some(ro),
            modified: Some(42),
            ..changes()
        },
    )
    .unwrap();
    let meta = fs.stat(f).unwrap();
    assert_eq!(meta.perms, ro);
    assert_eq!(meta.modified, Some(42));
}

#[test]
fn rename_keeps_the_node() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "old", FILE, perms(), OWNER).unwrap();
    fs.write(f, 0, b"data").unwrap();
    fs.set_stat(
        f,
        &StatChanges {
            name: Some("new".into()),
            ..changes()
        },
    )
    .unwrap();
    assert_eq!(fs.walk(root, "old").err(), Some(FileSystemError::NotFound));
    assert_eq!(fs.walk(root, "new").unwrap(), f);
    assert_eq!(read_all(&fs, f), b"data");
    // Renaming to its own name is a no-op, not a conflict.
    fs.set_stat(
        f,
        &StatChanges {
            name: Some("new".into()),
            ..changes()
        },
    )
    .unwrap();
}

#[test]
fn rename_inside_subdirectory() {
    let (fs, root) = ramfs();
    let d = fs.create(root, "d", DIR, perms(), OWNER).unwrap();
    let f = fs.create(d, "a", FILE, perms(), OWNER).unwrap();
    fs.set_stat(
        f,
        &StatChanges {
            name: Some("b".into()),
            ..changes()
        },
    )
    .unwrap();
    assert_eq!(fs.walk(d, "b").unwrap(), f);
    assert_eq!(fs.walk(root, "b").err(), Some(FileSystemError::NotFound));
}

#[test]
fn failed_set_stat_changes_nothing() {
    let (fs, root) = ramfs();
    let a = fs.create(root, "a", FILE, perms(), OWNER).unwrap();
    fs.create(root, "b", FILE, perms(), OWNER).unwrap();
    fs.write(a, 0, b"hello").unwrap();
    let conflicting = StatChanges {
        name: Some("b".into()),
        size: Some(1),
        perms: Some(Permissions::read_only()),
        modified: None,
        gid: None,
        uid: None,
    };
    assert_eq!(
        fs.set_stat(a, &conflicting).err(),
        Some(FileSystemError::AlreadyExists)
    );
    assert_eq!(fs.walk(root, "a").unwrap(), a);
    assert_eq!(read_all(&fs, a), b"hello");
    assert_eq!(fs.stat(a).unwrap().perms, perms());
}

#[test]
fn invalid_renames() {
    let (fs, root) = ramfs();
    let f = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    for name in ["", "..", "a/b"] {
        let rename = StatChanges {
            name: Some(name.into()),
            ..changes()
        };
        assert_eq!(
            fs.set_stat(f, &rename).err(),
            Some(FileSystemError::InvalidPath),
            "{name:?}"
        );
    }
    let rename_root = StatChanges {
        name: Some("x".into()),
        ..changes()
    };
    assert_eq!(
        fs.set_stat(root, &rename_root).err(),
        Some(FileSystemError::InvalidPath)
    );
}

#[test]
fn separate_attachments_are_independent_trees() {
    let a: RamFsProvider = RamFsProvider::attach("a", Unattached).unwrap();
    let b: RamFsProvider = RamFsProvider::attach("b", Unattached).unwrap();
    a.create(a.root().unwrap(), "only-in-a", FILE, perms(), OWNER)
        .unwrap();
    assert_eq!(
        b.walk(b.root().unwrap(), "only-in-a").err(),
        Some(FileSystemError::NotFound)
    );
}

// ---------------------------------------------------------------------------
// Through the VFS
// ---------------------------------------------------------------------------

#[test]
fn vfs_paths_over_ramfs_root() {
    let mut vfs = vfs();
    let root = vfs.root();
    let etc = vfs.create(root, "etc", DIR, perms(), OWNER).unwrap();
    let hosts = vfs.create(etc, "hosts", FILE, perms(), OWNER).unwrap();
    vfs.write(hosts, 0, b"127.0.0.1").unwrap();

    assert_eq!(vfs.resolve("/etc/hosts").unwrap(), hosts);
    assert_eq!(vfs.resolve("/etc/../etc/./hosts").unwrap(), hosts);
    let mut buf = [0u8; 16];
    let hosts = vfs.resolve("/etc/hosts").unwrap();
    let n = vfs.read(hosts, 0, &mut buf).unwrap();
    assert_eq!(&buf[..n], b"127.0.0.1");
}

#[test]
fn vfs_follows_ramfs_symlinks() {
    let mut vfs = vfs();
    let root = vfs.root();
    let f = vfs.create(root, "target", FILE, perms(), OWNER).unwrap();
    vfs.create(
        root,
        "abs",
        NodeData::Symlink {
            target: "/target".into(),
        },
        perms(),
        OWNER,
    )
    .unwrap();
    assert_eq!(vfs.resolve("/abs").unwrap(), f);
}

#[test]
fn vfs_attaches_a_second_ramfs_at_an_attachment_node() {
    let mut vfs = vfs();
    let root = vfs.root();
    vfs.create(
        root,
        "tmp",
        NodeData::Attachment(spec("ramfs", "tmp")),
        perms(),
        OWNER,
    )
    .unwrap();

    let tmp = vfs.resolve("/tmp").unwrap();
    assert_ne!(tmp.instance, root.instance);
    let scratch = vfs.create(tmp, "scratch", FILE, perms(), OWNER).unwrap();
    assert_eq!(vfs.resolve("/tmp/scratch").unwrap(), scratch);

    // The file lives only in the attached instance, and `..` leads back to the root.
    assert_eq!(
        vfs.resolve("/scratch").err(),
        Some(FileSystemError::NotFound)
    );
    assert_eq!(vfs.resolve("/tmp/..").unwrap(), root);

    // The attachment node itself can be removed from the parent.
    let attachment = vfs.resolve_no_follow("/tmp").unwrap();
    assert_eq!(
        vfs.stat(attachment).unwrap().kind,
        NodeData::Attachment(spec("ramfs", "tmp"))
    );
    vfs.remove(root, "tmp").unwrap();
    assert_eq!(vfs.resolve("/tmp").err(), Some(FileSystemError::NotFound));
}

#[test]
fn a_removed_file_lives_until_it_is_closed() {
    let (fs, root) = ramfs();
    let file = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.open(file, 0).unwrap();
    fs.open(file, 0).unwrap();
    fs.remove(root, "f").unwrap();
    assert_eq!(fs.walk(root, "f"), Err(FileSystemError::NotFound));

    fs.write(file, 0, b"still here").unwrap();
    fs.close(file).unwrap();
    assert_eq!(read_all(&fs, file), b"still here");
    let rename = StatChanges {
        name: Some("g".into()),
        ..changes()
    };
    assert_eq!(fs.set_stat(file, &rename), Err(FileSystemError::NotFound));
    fs.close(file).unwrap();
    assert_eq!(fs.stat(file).err(), Some(FileSystemError::Stale));
}

#[test]
fn a_replaced_file_lives_until_it_is_closed() {
    let (fs, root) = ramfs();
    let old = fs.create(root, "old", FILE, perms(), OWNER).unwrap();
    fs.write(old, 0, b"old").unwrap();
    fs.create(root, "new", FILE, perms(), OWNER).unwrap();
    fs.open(old, 0).unwrap();
    fs.rename(root, "new", root, "old").unwrap();
    assert_eq!(read_all(&fs, old), b"old");
    fs.close(old).unwrap();
    assert!(fs.stat(old).is_err());
}

#[test]
fn nothing_is_created_in_a_removed_directory() {
    let (fs, root) = ramfs();
    let dir = fs.create(root, "d", DIR, perms(), OWNER).unwrap();
    fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    fs.open(dir, 0).unwrap();
    fs.remove(root, "d").unwrap();
    assert_eq!(
        fs.create(dir, "x", FILE, perms(), OWNER),
        Err(FileSystemError::NotFound)
    );
    assert_eq!(
        fs.rename(root, "f", dir, "f"),
        Err(FileSystemError::NotFound)
    );
    fs.close(dir).unwrap();
}

#[test]
fn changes_update_the_modification_time() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TIME: AtomicU64 = AtomicU64::new(1);
    struct Ticking;
    impl Clock for Ticking {
        fn now() -> Option<u64> {
            Some(TIME.load(Ordering::SeqCst))
        }
    }
    let at = |time| TIME.store(time, Ordering::SeqCst);
    let fs = RamFsProvider::<Ticking>::attach("", Unattached).unwrap();
    let root = fs.root().unwrap();
    let modified = |node| fs.stat(node).unwrap().modified;

    at(2);
    let file = fs.create(root, "f", FILE, perms(), OWNER).unwrap();
    assert_eq!((modified(root), modified(file)), (Some(2), Some(2)));
    at(3);
    fs.write(file, 0, b"x").unwrap();
    assert_eq!((modified(root), modified(file)), (Some(2), Some(3)));
    at(4);
    let size = StatChanges {
        size: Some(0),
        ..changes()
    };
    fs.set_stat(file, &size).unwrap();
    assert_eq!(modified(file), Some(4));
    let mode = StatChanges {
        perms: Some(perms()),
        modified: Some(1),
        ..changes()
    };
    fs.set_stat(file, &mode).unwrap();
    assert_eq!(modified(file), Some(1));
    at(5);
    fs.remove(root, "f").unwrap();
    assert_eq!(modified(root), Some(5));
}
