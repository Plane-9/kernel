//! Runs the driver on images made by e2fsprogs, and checks its work with them.

use std::{
    format,
    path::{Path, PathBuf},
    process::Command,
    string::String,
    sync::{Arc, Mutex},
    vec::Vec,
};

use block::BlockDevice;
use fsp::{
    AttachSpec, FileSystemError, FileSystemProvider, NodeData, NodeKind, Owner, Permissions,
    StatChanges, Unattached,
};

use crate::{Attr, DeviceSource, Ext4, Ext4Error, Ext4Fs, FileKind, NewNode, ROOT_INODE};

const NOW: u64 = 1_700_000_000;

fn now() -> u64 {
    NOW
}

struct MemDisk {
    data: Mutex<Vec<u8>>,
    flushes: Mutex<usize>,
    /// Writes after this many flushes are lost, like on a power cut.
    cut_after: Mutex<Option<usize>>,
}

impl MemDisk {
    fn new(data: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            data: Mutex::new(data),
            flushes: Mutex::new(0),
            cut_after: Mutex::new(None),
        })
    }

    fn lost(&self) -> bool {
        self.cut_after
            .lock()
            .unwrap()
            .is_some_and(|n| *self.flushes.lock().unwrap() >= n)
    }
}

impl BlockDevice for MemDisk {
    fn block_size(&self) -> usize {
        512
    }

    fn block_count(&self) -> u64 {
        self.data.lock().unwrap().len() as u64 / 512
    }

    fn read_blocks(&self, first: u64, buf: &mut [u8]) -> fsp::Result<()> {
        let data = self.data.lock().unwrap();
        let start = first as usize * 512;
        let src = data
            .get(start..start + buf.len())
            .ok_or(FileSystemError::OutOfBounds)?;
        buf.copy_from_slice(src);
        Ok(())
    }

    fn write_blocks(&self, first: u64, buf: &[u8]) -> fsp::Result<()> {
        if self.lost() {
            return Ok(());
        }
        let mut data = self.data.lock().unwrap();
        let start = first as usize * 512;
        data.get_mut(start..start + buf.len())
            .ok_or(FileSystemError::OutOfBounds)?
            .copy_from_slice(buf);
        Ok(())
    }

    fn flush(&self) -> fsp::Result<()> {
        *self.flushes.lock().unwrap() += 1;
        Ok(())
    }
}

fn tool(name: &str) -> PathBuf {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/sbin", "/usr/sbin"].map(PathBuf::from))
        .map(|dir| dir.join(name))
        .find(|p| p.exists())
        .unwrap_or_else(|| panic!("{name} not found: the ext4 tests need e2fsprogs"))
}

struct Image {
    dir: PathBuf,
    path: PathBuf,
}

impl Drop for Image {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Default ext4: journal with checksums, metadata_csum, 64bit, dir_index.
const MODERN: &[&str] = &["-b", "4096"];
/// What scripts/make-disk.sh makes.
const SCRIPT: &[&str] = &[
    "-b",
    "4096",
    "-O",
    "^has_journal,^metadata_csum,^resize_inode,^dir_index,^huge_file",
];
/// Small blocks, a journal without checksums, 32-bit descriptors, several groups.
const SMALL: &[&str] = &[
    "-b",
    "1024",
    "-g",
    "1024",
    "-N",
    "2048",
    "-O",
    "^metadata_csum,^64bit",
];

fn populate(root: &Path) {
    std::fs::create_dir_all(root.join("dir/sub")).unwrap();
    std::fs::create_dir_all(root.join("many")).unwrap();
    std::fs::write(root.join("hello.txt"), "hello ext4\n").unwrap();
    std::fs::write(root.join("empty"), "").unwrap();
    std::fs::write(root.join("big.txt"), big_text()).unwrap();
    std::fs::write(root.join("dir/sub/file.txt"), "nested\n").unwrap();
    std::os::unix::fs::symlink("hello.txt", root.join("fast-link")).unwrap();
    std::os::unix::fs::symlink(slow_target(), root.join("slow-link")).unwrap();
    for i in 0..200 {
        std::fs::write(root.join(format!("many/entry_with_a_long_name_{i:03}")), "").unwrap();
    }
}

fn big_text() -> String {
    (1..=20000).map(|i| format!("{i}\n")).collect()
}

fn slow_target() -> String {
    "d/".repeat(40) + "target"
}

fn image(name: &str, opts: &[&str], size: &str) -> Image {
    let dir = std::env::temp_dir().join(format!("plane9-ext4-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("root");
    std::fs::create_dir_all(&root).unwrap();
    populate(&root);
    let path = dir.join("disk.img");
    let out = Command::new(tool("mke2fs"))
        .env("E2FSPROGS_FAKE_TIME", NOW.to_string())
        .args(["-q", "-F", "-t", "ext4", "-E", "root_owner=0:0", "-d"])
        .arg(&root)
        .args(opts)
        .arg(&path)
        .arg(size)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "mke2fs: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // mke2fs writes linear directories; this hashes the big ones where dir_index is on.
    let out = Command::new(tool("e2fsck"))
        .arg("-fyD")
        .arg(&path)
        .output()
        .unwrap();
    assert!(matches!(out.status.code(), Some(0 | 1)), "e2fsck -D failed");
    Image { dir, path }
}

impl Image {
    fn disk(&self) -> Arc<MemDisk> {
        MemDisk::new(std::fs::read(&self.path).unwrap())
    }

    fn save(&self, disk: &MemDisk) {
        std::fs::write(&self.path, &*disk.data.lock().unwrap()).unwrap();
    }

    fn fsck(&self) {
        let out = Command::new(tool("e2fsck"))
            .arg("-fn")
            .arg(&self.path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "e2fsck found problems:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Lets e2fsck replay the journal and repair, then demands a clean check.
    fn recover(&self) {
        let out = Command::new(tool("e2fsck"))
            .arg("-fy")
            .arg(&self.path)
            .output()
            .unwrap();
        assert!(
            matches!(out.status.code(), Some(0 | 1)),
            "e2fsck could not recover:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
        self.fsck();
    }

    fn debugfs(&self, request: &str) -> Vec<u8> {
        let out = Command::new(tool("debugfs"))
            .args(["-R", request])
            .arg(&self.path)
            .output()
            .unwrap();
        out.stdout
    }

    fn cat(&self, path: &str) -> Vec<u8> {
        self.debugfs(&format!("cat {path}"))
    }

    fn ls(&self, path: &str) -> String {
        let out = String::from_utf8(self.debugfs(&format!("ls -p {path}"))).unwrap();
        // debugfs also lists deleted entries, with inode 0.
        out.lines()
            .filter(|line| !line.starts_with("/0/"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn mount(disk: &Arc<MemDisk>) -> Ext4 {
    Ext4::mount(disk.clone(), now).unwrap()
}

fn read_all(fs: &Ext4, path: &str) -> Vec<u8> {
    let inode = fs.resolve(path.as_bytes()).unwrap();
    let mut buf = std::vec![0u8; inode.size() as usize];
    assert_eq!(fs.read_at(&inode, 0, &mut buf).unwrap(), buf.len());
    buf
}

fn ino(fs: &Ext4, path: &str) -> u32 {
    fs.resolve(path.as_bytes()).unwrap().ino
}

fn configs() -> [(&'static str, &'static [&'static str], &'static str); 3] {
    [
        ("modern", MODERN, "32M"),
        ("script", SCRIPT, "32M"),
        ("small", SMALL, "8M"),
    ]
}

#[test]
fn reads_what_mke2fs_wrote() {
    for (name, opts, size) in configs() {
        let img = image(&format!("read-{name}"), opts, size);
        let fs = mount(&img.disk());
        assert!(fs.is_writable(), "{name}");
        assert_eq!(read_all(&fs, "/hello.txt"), b"hello ext4\n");
        assert_eq!(read_all(&fs, "/big.txt"), big_text().as_bytes());
        assert_eq!(read_all(&fs, "/dir/sub/file.txt"), b"nested\n");
        assert_eq!(read_all(&fs, "/fast-link"), b"hello ext4\n");
        assert_eq!(read_all(&fs, "/empty"), b"");

        let slow = fs.resolve(b"/").unwrap();
        let slow = fs.lookup(&slow, b"slow-link").unwrap().unwrap();
        let slow = fs.read_inode(slow).unwrap();
        assert_eq!(fs.read_link(&slow).unwrap(), slow_target().as_bytes());

        let many = fs.read_dir(&fs.resolve(b"/many").unwrap()).unwrap();
        assert_eq!(many.len(), 202, "{name}");
        assert_eq!(fs.resolve(b"/missing").unwrap_err(), Ext4Error::NotFound);
    }
}

#[test]
fn writes_files() {
    for (name, opts, size) in configs() {
        let img = image(&format!("write-{name}"), opts, size);
        let disk = img.disk();
        let fs = mount(&disk);
        let root = ROOT_INODE;

        let f = fs
            .create(root, b"new.bin", NewNode::File, 0o644, Owner::default())
            .unwrap();
        let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let mut done = 0;
        while done < data.len() {
            done += fs.write(f, done as u64, &data[done..]).unwrap();
        }
        // Overwrite across a block boundary, then append past a hole.
        fs.write(f, 4090, b"0123456789").unwrap();
        fs.write(f, 400_000, b"tail").unwrap();

        let mut expect = data.clone();
        expect[4090..4100].copy_from_slice(b"0123456789");
        expect.resize(400_000, 0);
        expect.extend_from_slice(b"tail");
        assert_eq!(read_all(&fs, "/new.bin"), expect, "{name}");

        // Rewrite part of a file mke2fs made.
        fs.write(ino(&fs, "/hello.txt"), 6, b"EXT4").unwrap();
        assert_eq!(read_all(&fs, "/hello.txt"), b"hello EXT4\n");

        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
        assert_eq!(img.cat("/new.bin"), expect, "{name}");
        assert_eq!(img.cat("/hello.txt"), b"hello EXT4\n");
    }
}

#[test]
fn truncates_and_grows() {
    for (name, opts, size) in configs() {
        let img = image(&format!("trunc-{name}"), opts, size);
        let disk = img.disk();
        let fs = mount(&disk);
        let big = ino(&fs, "/big.txt");

        fs.truncate(big, 5000).unwrap();
        assert_eq!(read_all(&fs, "/big.txt"), &big_text().as_bytes()[..5000]);
        fs.truncate(big, 3).unwrap();
        fs.truncate(big, 9000).unwrap();
        let mut expect = b"1\n2".to_vec();
        expect.resize(9000, 0);
        assert_eq!(read_all(&fs, "/big.txt"), expect, "{name}");
        fs.truncate(big, 0).unwrap();
        assert_eq!(read_all(&fs, "/big.txt"), b"");

        assert_eq!(
            fs.truncate(ino(&fs, "/dir"), 0).unwrap_err(),
            Ext4Error::IsADirectory
        );
        let gid = fs.read_inode(big).unwrap().gid();
        fs.set_attr(
            big,
            &Attr {
                perm: Some(0o600),
                uid: Some(70000),
                mtime: Some(1234),
                ..Attr::default()
            },
        )
        .unwrap();
        let inode = fs.read_inode(big).unwrap();
        assert_eq!((inode.mode() & 0o777, inode.mtime()), (0o600, 1234));
        assert_eq!((inode.uid(), inode.gid()), (70000, gid));

        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
    }
}

#[test]
fn builds_deep_extent_trees() {
    for (name, opts, size) in configs() {
        let img = image(&format!("tree-{name}"), opts, size);
        let disk = img.disk();
        let fs = mount(&disk);
        let bs = fs.superblock().block_size as usize;
        let a = fs
            .create(ROOT_INODE, b"a", NewNode::File, 0o644, Owner::default())
            .unwrap();
        let b = fs
            .create(ROOT_INODE, b"b", NewNode::File, 0o644, Owner::default())
            .unwrap();

        // Alternating single-block writes keep both files fragmented.
        let blocks = 1500;
        for i in 0..blocks {
            fs.write(a, (i * bs) as u64, &std::vec![(i % 251) as u8; bs])
                .unwrap();
            fs.write(b, (i * bs) as u64, &std::vec![(i % 13) as u8; bs])
                .unwrap();
        }
        let expect: Vec<u8> = (0..blocks)
            .flat_map(|i| std::vec![(i % 251) as u8; bs])
            .collect();
        assert_eq!(read_all(&fs, "/a"), expect, "{name}");

        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
        assert_eq!(img.cat("/a"), expect);

        let fs = mount(&disk);
        fs.truncate(a, (blocks / 3 * bs) as u64 + 1).unwrap();
        fs.unlink(ROOT_INODE, b"b").unwrap();
        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();

        let fs = mount(&disk);
        fs.truncate(a, 10).unwrap();
        assert_eq!(read_all(&fs, "/a"), &expect[..10]);
        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
    }
}

#[test]
fn creates_and_removes_nodes() {
    for (name, opts, size) in configs() {
        let img = image(&format!("nodes-{name}"), opts, size);
        let disk = img.disk();
        let fs = mount(&disk);

        let d = fs
            .create(
                ROOT_INODE,
                b"newdir",
                NewNode::Directory,
                0o755,
                Owner::default(),
            )
            .unwrap();
        let f = fs
            .create(d, b"inner.txt", NewNode::File, 0o644, Owner::default())
            .unwrap();
        fs.write(f, 0, b"inside\n").unwrap();
        fs.create(
            d,
            b"short",
            NewNode::Symlink(b"inner.txt"),
            0o777,
            Owner::default(),
        )
        .unwrap();
        let long = "x/".repeat(100) + "end";
        fs.create(
            d,
            b"long",
            NewNode::Symlink(long.as_bytes()),
            0o777,
            Owner::default(),
        )
        .unwrap();
        assert_eq!(read_all(&fs, "/newdir/short"), b"inside\n");
        let link = fs
            .read_inode(
                fs.lookup(&fs.read_inode(d).unwrap(), b"long")
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(fs.read_link(&link).unwrap(), long.as_bytes());

        assert_eq!(
            fs.create(d, b"inner.txt", NewNode::File, 0o644, Owner::default())
                .unwrap_err(),
            Ext4Error::AlreadyExists
        );
        assert_eq!(
            fs.create(ROOT_INODE, b"a/b", NewNode::File, 0o644, Owner::default())
                .unwrap_err(),
            Ext4Error::InvalidName
        );
        assert_eq!(
            fs.unlink(ROOT_INODE, b"newdir").unwrap_err(),
            Ext4Error::NotEmpty
        );

        // Enough entries to need new directory blocks, in a directory mke2fs may have hashed.
        let many = ino(&fs, "/many");
        let hashed = fs.read_inode(many).unwrap().flags() & 0x1000 != 0;
        assert_eq!(hashed, name != "script", "{name}");
        for i in 0..300 {
            let name = format!("extra_with_a_longer_name_{i:04}");
            fs.create(
                many,
                name.as_bytes(),
                NewNode::File,
                0o644,
                Owner::default(),
            )
            .unwrap();
        }
        for i in (0..200).step_by(2) {
            fs.unlink(many, format!("entry_with_a_long_name_{i:03}").as_bytes())
                .unwrap();
        }
        assert_eq!(
            fs.read_dir(&fs.read_inode(many).unwrap()).unwrap().len(),
            2 + 100 + 300
        );

        // Renames: same directory, across directories, and a directory moving.
        fs.rename(ROOT_INODE, b"hello.txt", ROOT_INODE, b"hi.txt")
            .unwrap();
        fs.rename(ROOT_INODE, b"hi.txt", d, b"hi.txt").unwrap();
        fs.rename(ROOT_INODE, b"dir", d, b"moved").unwrap();
        assert_eq!(
            fs.rename(d, b"moved", ino(&fs, "/newdir/moved/sub"), b"loop")
                .unwrap_err(),
            Ext4Error::InvalidArgument
        );
        assert_eq!(read_all(&fs, "/newdir/hi.txt"), b"hello ext4\n");
        assert_eq!(read_all(&fs, "/newdir/moved/sub/file.txt"), b"nested\n");
        assert_eq!(ino(&fs, "/newdir/moved/.."), d);

        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
        assert_eq!(img.cat("/newdir/inner.txt"), b"inside\n");
        assert!(img.ls("/many").contains("extra_with_a_longer_name_0299"));
        assert!(!img.ls("/many").contains("entry_with_a_long_name_000"));

        // Empty it all again.
        let fs = mount(&disk);
        let d = ino(&fs, "/newdir");
        for name in ["inner.txt", "short", "long", "hi.txt"] {
            fs.unlink(d, name.as_bytes()).unwrap();
        }
        let moved = ino(&fs, "/newdir/moved");
        let sub = ino(&fs, "/newdir/moved/sub");
        fs.unlink(sub, b"file.txt").unwrap();
        fs.unlink(moved, b"sub").unwrap();
        fs.unlink(d, b"moved").unwrap();
        fs.unlink(ROOT_INODE, b"newdir").unwrap();
        assert_eq!(fs.resolve(b"/newdir").unwrap_err(), Ext4Error::NotFound);
        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
    }
}

#[test]
fn journal_replays_after_a_crash() {
    let img = image("crash", MODERN, "32M");
    let disk = img.disk();
    let fs = mount(&disk);
    let f = fs
        .create(ROOT_INODE, b"kept", NewNode::File, 0o644, Owner::default())
        .unwrap();
    fs.write(f, 0, b"before the crash\n").unwrap();

    // Two more flushes let the next transaction commit, but never reach its place.
    let flushes = *disk.flushes.lock().unwrap();
    *disk.cut_after.lock().unwrap() = Some(flushes + 2);
    fs.create(
        ROOT_INODE,
        b"committed",
        NewNode::Directory,
        0o755,
        Owner::default(),
    )
    .unwrap();
    drop(fs);
    *disk.cut_after.lock().unwrap() = None;
    img.save(&disk);

    // The log holds a transaction, so the driver won't write before a replay.
    assert!(!mount(&disk).is_writable());
    img.recover();
    assert_eq!(img.cat("/kept"), b"before the crash\n");
    assert!(img.ls("/").contains("committed"));

    let disk = img.disk();
    let fs = mount(&disk);
    assert!(fs.is_writable());
    assert_eq!(
        fs.resolve(b"/committed").unwrap().kind(),
        FileKind::Directory
    );
}

#[test]
fn journal_drops_uncommitted_transactions() {
    let img = image("torn", SMALL, "8M");
    let disk = img.disk();
    let fs = mount(&disk);
    fs.create(ROOT_INODE, b"kept", NewNode::File, 0o644, Owner::default())
        .unwrap();

    let flushes = *disk.flushes.lock().unwrap();
    *disk.cut_after.lock().unwrap() = Some(flushes + 1);
    fs.create(
        ROOT_INODE,
        b"dropped",
        NewNode::File,
        0o644,
        Owner::default(),
    )
    .unwrap();
    drop(fs);
    *disk.cut_after.lock().unwrap() = None;
    img.save(&disk);

    assert!(mount(&disk).is_writable());
    img.recover();
    let root = img.ls("/");
    assert!(root.contains("kept") && !root.contains("dropped"), "{root}");
}

static PROVIDER_DISK: Mutex<Option<Arc<MemDisk>>> = Mutex::new(None);
/// Provider tests share `PROVIDER_DISK`, so they take turns.
static PROVIDER_LOCK: Mutex<()> = Mutex::new(());

fn needs_recovery(disk: &MemDisk) -> bool {
    disk.data.lock().unwrap()[1024 + 0x60] & 0x4 != 0
}

struct TestSource;

impl DeviceSource for TestSource {
    fn open(_: &str) -> fsp::Result<Arc<dyn BlockDevice>> {
        Ok(PROVIDER_DISK.lock().unwrap().clone().unwrap())
    }

    fn now() -> u64 {
        NOW
    }
}

#[test]
fn provider_round_trip() {
    let _turn = PROVIDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let img = image("provider", MODERN, "32M");
    let disk = img.disk();
    *PROVIDER_DISK.lock().unwrap() = Some(disk.clone());
    let p = Ext4Fs::<TestSource>::attach("", Unattached).unwrap();
    let root = p.root().unwrap();

    let file = p
        .create(
            root,
            "notes.txt",
            NodeData::File { size: None },
            Permissions::read_write(),
            Owner::default(),
        )
        .unwrap();
    assert_eq!(p.write(file, 0, b"some notes").unwrap(), 10);
    let mut buf = [0u8; 32];
    assert_eq!(p.read(file, 0, &mut buf).unwrap(), 10);
    assert_eq!(&buf[..10], b"some notes");
    assert_eq!(p.stat(file).unwrap().size(), Some(10));

    let rename = StatChanges {
        name: Some("renamed.txt".into()),
        ..Default::default()
    };
    p.set_stat(file, &rename).unwrap();
    assert_eq!(p.walk(root, "renamed.txt").unwrap(), file);
    assert_eq!(
        p.walk(root, "notes.txt").unwrap_err(),
        FileSystemError::NotFound
    );

    let owner = Owner {
        uid: 1000,
        gid: 70000,
    };
    let dir = p
        .create(root, "sub", NodeData::Directory, Permissions::all(), owner)
        .unwrap();
    assert_eq!(p.stat(dir).unwrap().owner, owner);
    p.rename(root, "renamed.txt", dir, "inside.txt").unwrap();
    let mut entries = Vec::new();
    p.read_dir(dir, 0, &mut entries).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "inside.txt");

    p.remove(dir, "inside.txt").unwrap();
    assert_eq!(p.stat(file).unwrap_err(), FileSystemError::Stale);
    let link = p
        .create(
            root,
            "ln",
            NodeData::Symlink {
                target: "sub".into(),
            },
            Permissions::all(),
            Owner::default(),
        )
        .unwrap();
    assert!(matches!(p.stat(link).unwrap().kind, NodeData::Symlink { target } if target == "sub"));

    drop(p);
    img.save(&disk);
    img.fsck();
}

#[test]
fn provider_stores_attachments() {
    let _turn = PROVIDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let img = image("attach", MODERN, "32M");
    let disk = img.disk();
    *PROVIDER_DISK.lock().unwrap() = Some(disk.clone());
    let p = Ext4Fs::<TestSource>::attach("", Unattached).unwrap();
    let root = p.root().unwrap();

    let disk2 = AttachSpec {
        provider: "ext4".into(),
        args: "/dev/blk1".into(),
    };
    let scratch = AttachSpec {
        provider: "ramfs".into(),
        args: String::new(),
    };
    for (name, spec) in [("disk2", &disk2), ("scratch", &scratch)] {
        let node = p
            .create(
                root,
                name,
                NodeData::Attachment(spec.clone()),
                Permissions::all(),
                Owner::default(),
            )
            .unwrap();
        assert_eq!(
            p.stat(node).unwrap().kind,
            NodeData::Attachment(spec.clone())
        );
    }
    let fake = NodeData::Symlink {
        target: "//:ramfs".into(),
    };
    assert_eq!(
        p.create(root, "fake", fake, Permissions::all(), Owner::default())
            .unwrap_err(),
        FileSystemError::InvalidArgument
    );
    let mut entries = Vec::new();
    p.read_dir(root, 0, &mut entries).unwrap();
    let kind = |name: &str| entries.iter().find(|e| e.name == name).unwrap().kind;
    assert_eq!(kind("disk2"), NodeKind::Attachment);
    assert_eq!(kind("fast-link"), NodeKind::Symlink);

    // A second instance on the same disk shares the mount; the last detach unmounts it.
    let q = Ext4Fs::<TestSource>::attach("", Unattached).unwrap();
    assert!(std::ptr::eq(p.fs(), q.fs()));
    assert!(needs_recovery(&disk));
    p.detach().unwrap();
    drop(p);
    assert!(needs_recovery(&disk));
    q.detach().unwrap();
    assert!(!needs_recovery(&disk));
    drop(q);

    img.save(&disk);
    img.fsck();
    let stat = String::from_utf8(img.debugfs("stat /disk2")).unwrap();
    assert!(stat.contains("//:ext4/:/dev/blk1"), "{stat}");
}

#[test]
fn removed_files_live_until_they_are_closed() {
    for (name, opts, size) in configs() {
        let img = image(&format!("orphan-{name}"), opts, size);
        let disk = img.disk();
        let fs = mount(&disk);
        let new = |name: &[u8]| {
            let ino = fs
                .create(ROOT_INODE, name, NewNode::File, 0o644, Owner::default())
                .unwrap();
            fs.write(ino, 0, name).unwrap();
            fs.open(ino).unwrap();
            ino
        };
        let files = [new(b"a"), new(b"b"), new(b"c")];
        fs.open(files[0]).unwrap();
        fs.unlink(ROOT_INODE, b"a").unwrap();
        // Replacing a file removes it too.
        fs.rename(ROOT_INODE, b"empty", ROOT_INODE, b"b").unwrap();
        fs.unlink(ROOT_INODE, b"c").unwrap();

        fs.close(files[0]).unwrap();
        fs.write(files[0], 1, b"nother").unwrap();
        let mut buf = [0; 16];
        let inode = fs.read_inode(files[0]).unwrap();
        assert_eq!(fs.read_at(&inode, 0, &mut buf).unwrap(), 7);
        assert_eq!(&buf[..7], b"another", "{name}");

        // From the middle of the list, then its ends.
        for file in [files[1], files[0], files[2]] {
            fs.close(file).unwrap();
            assert_eq!(fs.write(file, 0, b"x"), Err(Ext4Error::Stale), "{name}");
            assert_eq!(fs.open(file), Err(Ext4Error::Stale), "{name}");
        }
        fs.unmount().unwrap();
        img.save(&disk);
        img.fsck();
    }
}

#[test]
fn an_open_removed_directory_takes_no_entries() {
    let img = image("orphan-dir", MODERN, "32M");
    let disk = img.disk();
    let fs = mount(&disk);
    let owner = Owner::default();
    let dir = fs
        .create(ROOT_INODE, b"d", NewNode::Directory, 0o755, owner)
        .unwrap();
    fs.open(dir).unwrap();
    fs.unlink(ROOT_INODE, b"d").unwrap();
    assert_eq!(
        fs.create(dir, b"x", NewNode::File, 0o644, owner),
        Err(Ext4Error::Stale)
    );
    fs.close(dir).unwrap();
    fs.unmount().unwrap();
    img.save(&disk);
    img.fsck();
}

#[test]
fn orphans_are_freed_after_a_crash() {
    for (name, opts, size) in configs() {
        let img = image(&format!("orphan-crash-{name}"), opts, size);
        let disk = img.disk();
        let fs = mount(&disk);
        for (file, path) in [("/hello.txt", "hello.txt"), ("/big.txt", "big.txt")] {
            fs.open(ino(&fs, file)).unwrap();
            fs.unlink(ROOT_INODE, path.as_bytes()).unwrap();
        }
        // The machine stops here, without closing or unmounting.
        img.save(&disk);

        // Without a journal the next mount frees them itself.
        if name == "script" {
            let fs = mount(&disk);
            assert!(fs.is_writable());
            fs.unmount().unwrap();
            img.save(&disk);
            img.fsck();
        } else {
            img.recover();
        }
        assert!(!img.ls("/").contains("hello.txt"));
    }
}
