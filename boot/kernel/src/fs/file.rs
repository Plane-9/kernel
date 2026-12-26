// SPDX-License-Identifier: MPL-2.0

use core::sync::atomic::{AtomicU64, Ordering};

use alloc::{string::String, vec::Vec};
use fsp::{OPEN_READ, OPEN_WRITE};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::fs::{
    self, Credentials, DirEntry, FileSystemError, Metadata, Node, NodeData, Path, Permissions,
    Result, StatChanges, pipe, server,
};
use crate::task::WaitQueue;

/// The files being appended to: the end must not move between finding it and writing there.
static APPENDING: Mutex<Vec<Node>> = Mutex::new(Vec::new());
static APPENDED: WaitQueue = WaitQueue::new();

/// The right to append to a node, one holder at a time.
struct Appending(Node);

impl Appending {
    fn new(node: Node) -> Result<Self> {
        APPENDED.wait_until(|| {
            let mut appending = APPENDING.lock();
            if appending.contains(&node) {
                return None;
            }
            appending.push(node);
            Some(())
        })?;
        Ok(Appending(node))
    }
}

impl Drop for Appending {
    fn drop(&mut self) {
        without_interrupts(|| APPENDING.lock().retain(|node| *node != self.0));
        APPENDED.wake_all();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
    Current(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileMode {
    Read,
    Write,
    ReadWrite,
}

impl FileMode {
    pub fn is_read(self) -> bool {
        matches!(self, FileMode::Read | FileMode::ReadWrite)
    }

    pub fn is_write(self) -> bool {
        matches!(self, FileMode::Write | FileMode::ReadWrite)
    }
}

/// Not `Clone`: copies would each advance their own offset.
/// Dropping it closes the node.
#[derive(Debug)]
pub struct File {
    backend: Backend,
    offset: AtomicU64,
    mode: FileMode,
    append: bool,
    is_dir: bool,
}

#[derive(Debug)]
enum Backend {
    /// The real path at open time and the node it led to.
    Node(Path, Node),
    Pipe(pipe::End),
    Server(server::Endpoint),
}

impl File {
    pub fn open(path: &Path) -> Result<Self> {
        OpenOptions::new().read(true).open(path)
    }

    pub fn create(path: &Path) -> Result<Self> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
    }

    pub fn options() -> OpenOptions {
        OpenOptions::new()
    }

    /// A new pipe: what is written to the second file is read from the first.
    pub fn pipe() -> (File, File) {
        let (read, write) = pipe::pipe();
        let end = |end, mode| File {
            backend: Backend::Pipe(end),
            offset: AtomicU64::new(0),
            mode,
            append: false,
            is_dir: false,
        };
        (end(read, FileMode::Read), end(write, FileMode::Write))
    }

    /// The server's end of the provider type `name`: requests are read, replies written.
    pub fn serve(name: &str) -> Result<File> {
        Ok(File {
            backend: Backend::Server(server::serve(name)?),
            offset: AtomicU64::new(0),
            mode: FileMode::ReadWrite,
            append: false,
            is_dir: false,
        })
    }

    /// The `abi::poll_events` that are ready, and for files that do not announce changes,
    /// how many milliseconds to wait before asking again.
    pub fn poll(&self) -> Result<(i16, Option<u64>)> {
        match &self.backend {
            Backend::Pipe(end) => Ok((end.poll(), None)),
            Backend::Server(end) => Ok((end.poll(), None)),
            Backend::Node(_, node) => {
                let provider = fs::provider_of(*node)?;
                let ready = provider.poll(node.id)? as i16;
                Ok((ready, Some(provider.poll_period())))
            }
        }
    }

    /// Reads at `offset`, leaving the position alone.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.require(self.mode.is_read())?;
        let node = self.vfs_node()?;
        fs::provider_of(node)?.read(node.id, offset, buf)
    }

    /// Writes at `offset`, or at the end if the file appends, leaving the position alone.
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> Result<usize> {
        self.require(self.mode.is_write())?;
        let node = self.vfs_node()?;
        if self.append {
            return Ok(self.append_to(node, buf)?.1);
        }
        fs::provider_of(node)?.write(node.id, offset, buf)
    }

    /// Writes at the end of `node`. Returns where that was and the bytes written.
    fn append_to(&self, node: Node, buf: &[u8]) -> Result<(u64, usize)> {
        let provider = fs::provider_of(node)?;
        // Only files with a size have an end to agree on, and a device may block for long.
        let Some(_) = provider.stat(node.id)?.size() else {
            return Ok((0, provider.write(node.id, 0, buf)?));
        };
        let _appending = Appending::new(node)?;
        let end = provider.stat(node.id)?.size().unwrap_or(0);
        Ok((end, provider.write(node.id, end, buf)?))
    }

    /// Returns the next request, or `None` if this is not the server's end of a provider.
    pub fn receive(&self, max: usize) -> Option<Result<Vec<u8>>> {
        match &self.backend {
            Backend::Server(end) => Some(end.receive(max)),
            _ => None,
        }
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.require(self.mode.is_read())?;
        let node = match &self.backend {
            Backend::Node(_, node) => *node,
            Backend::Pipe(end) => return end.read(buf),
            Backend::Server(end) => {
                let request = end.receive(buf.len())?;
                buf[..request.len()].copy_from_slice(&request);
                return Ok(request.len());
            }
        };
        let provider = fs::provider_of(node)?;
        let offset = self.reserve(buf.len());
        let read = provider.read(node.id, offset, buf);
        self.unreserve(buf.len(), &read);
        read
    }

    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        self.require(self.mode.is_write())?;
        let node = match &self.backend {
            Backend::Node(_, node) => *node,
            Backend::Pipe(end) => return end.write(buf),
            Backend::Server(end) => return end.write(buf),
        };
        if self.append {
            let (offset, written) = self.append_to(node, buf)?;
            self.offset.store(offset + written as u64, Ordering::SeqCst);
            return Ok(written);
        }
        let provider = fs::provider_of(node)?;
        let offset = self.reserve(buf.len());
        let written = provider.write(node.id, offset, buf);
        self.unreserve(buf.len(), &written);
        written
    }

    /// Moves the position past `len` bytes before the transfer, so tasks sharing this file
    /// never get the same range.
    fn reserve(&self, len: usize) -> u64 {
        self.offset.fetch_add(len as u64, Ordering::SeqCst)
    }

    /// Gives back what the transfer did not use.
    fn unreserve(&self, len: usize, done: &Result<usize>) {
        let unused = len - done.as_ref().map_or(0, |&n| n.min(len));
        self.offset.fetch_sub(unused as u64, Ordering::SeqCst);
    }

    pub fn read_exact(&self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.read(buf)? {
                0 => return Err(FileSystemError::UnexpectedEof),
                n => buf = &mut buf[n..],
            }
        }
        Ok(())
    }

    /// Reads the rest of the file. Fails with `OutOfBounds` if it is more than `max` bytes.
    pub fn read_up_to(&self, max: usize) -> Result<Vec<u8>> {
        let size = self
            .node()
            .and_then(|_| self.metadata().ok()?.size())
            .map(|size| size.saturating_sub(self.position()));
        fs::read_whole(size, max, |_, buf| self.read(buf))
    }

    pub fn read_to_end(&self) -> Result<Vec<u8>> {
        self.read_up_to(usize::MAX)
    }

    pub fn read_to_string(&self) -> Result<String> {
        String::from_utf8(self.read_to_end()?).map_err(|_| FileSystemError::InvalidData)
    }

    pub fn write_all(&self, mut buf: &[u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.write(buf)? {
                0 => return Err(FileSystemError::WriteZero),
                n => buf = &buf[n..],
            }
        }
        Ok(())
    }

    /// Positions stay within `i64`, so they never look like an error to userspace.
    pub fn seek(&self, pos: SeekFrom) -> Result<u64> {
        let valid = |offset: &u64| i64::try_from(*offset).is_ok();
        let offset = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => {
                let size = self
                    .metadata()?
                    .size()
                    .ok_or(FileSystemError::Unsupported)?;
                size.checked_add_signed(delta)
            }
            // One atomic step: tasks sharing this file may be moving it.
            SeekFrom::Current(delta) => {
                let add = |old: u64| old.checked_add_signed(delta).filter(valid);
                return self
                    .offset
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, add)
                    .ok()
                    .and_then(add)
                    .ok_or(FileSystemError::InvalidArgument);
            }
        };
        let offset = offset
            .filter(valid)
            .ok_or(FileSystemError::InvalidArgument)?;
        self.offset.store(offset, Ordering::SeqCst);
        Ok(offset)
    }

    pub fn position(&self) -> u64 {
        self.offset.load(Ordering::SeqCst)
    }

    pub fn metadata(&self) -> Result<Metadata> {
        let node = self.vfs_node()?;
        fs::with_vfs(|vfs| vfs.stat(node))
    }

    pub fn set_len(&self, size: u64) -> Result<()> {
        self.require(self.mode.is_write())?;
        let changes = StatChanges {
            size: Some(size),
            ..Default::default()
        };
        let node = self.vfs_node()?;
        fs::with_vfs(|vfs| vfs.set_stat(node, &changes))
    }

    /// Applies `changes` to the file, wherever it is now. The size only takes a file open for
    /// writing, as the permissions may have changed since.
    pub fn set_stat(&self, changes: &StatChanges) -> Result<()> {
        let node = self.vfs_node()?;
        if changes.size.is_some() && !self.mode.is_write() {
            return Err(FileSystemError::InvalidArgument);
        }
        let to_check = StatChanges {
            size: None,
            ..changes.clone()
        };
        fs::with_ns(|vfs, _, cred| {
            vfs.check_change(cred, node, &to_check)?;
            vfs.set_stat(node, changes)
        })
    }

    pub fn read_dir(&self) -> Result<Vec<DirEntry>> {
        self.require(self.mode.is_read())?;
        let node = self.vfs_node()?;
        fs::with_vfs(|vfs| vfs.read_dir_all(node))
    }

    /// The real path at open time; it does not follow later renames. `None` for channels.
    pub fn path(&self) -> Option<&Path> {
        match &self.backend {
            Backend::Node(path, _) => Some(path),
            Backend::Pipe(_) | Backend::Server(_) => None,
        }
    }

    /// `None` for channels.
    pub fn node(&self) -> Option<Node> {
        match &self.backend {
            Backend::Node(_, node) => Some(*node),
            Backend::Pipe(_) | Backend::Server(_) => None,
        }
    }

    fn vfs_node(&self) -> Result<Node> {
        self.node().ok_or(FileSystemError::Unsupported)
    }

    pub fn mode(&self) -> FileMode {
        self.mode
    }

    pub fn is_append(&self) -> bool {
        self.append
    }

    /// Cached on open, so this sends no request to the provider.
    pub fn is_dir(&self) -> bool {
        self.is_dir
    }

    fn require(&self, allowed: bool) -> Result<()> {
        if allowed {
            Ok(())
        } else {
            Err(FileSystemError::PermissionDenied)
        }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        if let Backend::Node(_, node) = self.backend {
            // Fails only if the provider is gone, which leaves nothing to close.
            let _ = fs::with_vfs(|vfs| vfs.close(node));
        }
    }
}

impl core::fmt::Write for File {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_all(s.as_bytes()).map_err(|_| core::fmt::Error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub truncate: bool,
    pub create: bool,
    pub create_new: bool,
    /// The permissions of a file this creates.
    pub perms: u16,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
            perms: fs::FILE_PERMS,
        }
    }
}

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read(mut self, read: bool) -> Self {
        self.read = read;
        self
    }

    pub fn write(mut self, write: bool) -> Self {
        self.write = write;
        self
    }

    /// Implies `write`.
    pub fn append(mut self, append: bool) -> Self {
        self.append = append;
        self
    }

    pub fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }

    pub fn create(mut self, create: bool) -> Self {
        self.create = create;
        self
    }

    pub fn create_new(mut self, create_new: bool) -> Self {
        self.create_new = create_new;
        self
    }

    pub fn perms(mut self, perms: u16) -> Self {
        self.perms = perms;
        self
    }

    pub fn open(self, path: &Path) -> Result<File> {
        open(path, self)
    }

    fn mode(&self) -> Result<FileMode> {
        let write = self.write || self.append;
        let mode = match (self.read, write) {
            (true, true) => FileMode::ReadWrite,
            (true, false) => FileMode::Read,
            (false, true) => FileMode::Write,
            (false, false) => return Err(FileSystemError::InvalidArgument),
        };
        let needs_write = self.truncate || self.create || self.create_new;
        if (needs_write && !write) || (self.truncate && self.append) {
            return Err(FileSystemError::InvalidArgument);
        }
        Ok(mode)
    }
}

pub fn open(path: &Path, options: OpenOptions) -> Result<File> {
    let mode = options.mode()?;
    let new_file = NodeData::File { size: None };
    let perms = Permissions::from_octal(options.perms);

    fs::with_ns(|vfs, ns, cred| {
        let located = match vfs.locate_in(ns, cred, path) {
            Ok(_) if options.create_new => return Err(FileSystemError::AlreadyExists),
            Ok(located) => {
                let read = if mode.is_read() { Credentials::READ } else { 0 };
                let write = if mode.is_write() {
                    Credentials::WRITE
                } else {
                    0
                };
                vfs.check(cred, located.node, read | write)?;
                located
            }
            Err(FileSystemError::NotFound) if options.create || options.create_new => {
                vfs.create_at_in(ns, cred, path, new_file, perms, fs::owner())?
            }
            Err(err) => return Err(err),
        };

        let meta = vfs.stat(located.node)?;
        if meta.is_dir() && mode.is_write() {
            return Err(FileSystemError::IsADirectory);
        }

        let mut flags = 0;
        if mode.is_read() {
            flags |= OPEN_READ;
        }
        if mode.is_write() {
            flags |= OPEN_WRITE;
        }
        // Built before truncating, so that a failure there still closes the node.
        let file = File {
            backend: Backend::Node(located.path, vfs.open(located.node, flags)?),
            offset: AtomicU64::new(0),
            mode,
            append: options.append,
            is_dir: meta.is_dir(),
        };

        // Devices have no known size, so `> /dev/cons` must not try to truncate them.
        if options.truncate && meta.size().is_some() {
            let changes = StatChanges {
                size: Some(0),
                ..Default::default()
            };
            vfs.set_stat(file.vfs_node()?, &changes)?;
        }

        Ok(file)
    })
}
