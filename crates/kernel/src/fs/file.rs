// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, vec::Vec};

use crate::fs::{
    self, DirEntry, FileSystemError, Metadata, Node, NodeData, Path, Permissions, Result,
    StatChanges,
};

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
#[derive(Debug)]
pub struct File {
    path: Path,
    node: Node,
    offset: u64,
    mode: FileMode,
    append: bool,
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

    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.require(self.mode.is_read())?;
        let (node, offset) = (self.node, self.offset);
        let read = fs::with_vfs(|vfs| vfs.read(node, offset, buf))?;
        self.offset += read as u64;
        Ok(read)
    }

    pub fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.require(self.mode.is_write())?;
        let (node, append, offset) = (self.node, self.append, self.offset);
        let (offset, written) = fs::with_vfs(|vfs| {
            let offset = if append {
                vfs.stat(node)?.size().unwrap_or(0)
            } else {
                offset
            };
            Ok((offset, vfs.write(node, offset, buf)?))
        })?;
        self.offset = offset + written as u64;
        Ok(written)
    }

    pub fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.read(buf)? {
                0 => return Err(FileSystemError::UnexpectedEof),
                n => buf = &mut buf[n..],
            }
        }
        Ok(())
    }

    pub fn read_to_end(&mut self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        let mut chunk = [0u8; 512];
        loop {
            match self.read(&mut chunk)? {
                0 => return Ok(data),
                n => data.extend_from_slice(&chunk[..n]),
            }
        }
    }

    pub fn read_to_string(&mut self) -> Result<String> {
        String::from_utf8(self.read_to_end()?).map_err(|_| FileSystemError::InvalidData)
    }

    pub fn write_all(&mut self, mut buf: &[u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.write(buf)? {
                0 => return Err(FileSystemError::WriteZero),
                n => buf = &buf[n..],
            }
        }
        Ok(())
    }

    pub fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        let offset = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => {
                let size = self
                    .metadata()?
                    .size()
                    .ok_or(FileSystemError::Unsupported)?;
                size.checked_add_signed(delta)
            }
            SeekFrom::Current(delta) => self.offset.checked_add_signed(delta),
        };
        self.offset = offset.ok_or(FileSystemError::InvalidArgument)?;
        Ok(self.offset)
    }

    pub fn position(&self) -> u64 {
        self.offset
    }

    pub fn metadata(&self) -> Result<Metadata> {
        fs::with_vfs(|vfs| vfs.stat(self.node))
    }

    pub fn set_len(&self, size: u64) -> Result<()> {
        self.require(self.mode.is_write())?;
        let changes = StatChanges {
            size: Some(size),
            ..Default::default()
        };
        fs::with_vfs(|vfs| vfs.set_stat(self.node, &changes))
    }

    pub fn read_dir(&self) -> Result<Vec<DirEntry>> {
        self.require(self.mode.is_read())?;
        fs::with_vfs(|vfs| vfs.read_dir_all(self.node))
    }

    /// The real path at open time; it does not follow later renames.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn node(&self) -> Node {
        self.node
    }

    pub fn mode(&self) -> FileMode {
        self.mode
    }

    pub fn is_append(&self) -> bool {
        self.append
    }

    fn require(&self, allowed: bool) -> Result<()> {
        if allowed {
            Ok(())
        } else {
            Err(FileSystemError::PermissionDenied)
        }
    }
}

impl core::fmt::Write for File {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_all(s.as_bytes()).map_err(|_| core::fmt::Error)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub truncate: bool,
    pub create: bool,
    pub create_new: bool,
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
    let perms = Permissions::from_octal(fs::FILE_PERMS);

    fs::with_vfs(|vfs| {
        let located = match vfs.locate(path) {
            Ok(_) if options.create_new => return Err(FileSystemError::AlreadyExists),
            Ok(located) => located,
            Err(FileSystemError::NotFound) if options.create || options.create_new => {
                vfs.create_at(path, new_file, perms)?
            }
            Err(err) => return Err(err),
        };

        let meta = vfs.stat(located.node)?;
        if meta.is_dir() && mode.is_write() {
            return Err(FileSystemError::IsADirectory);
        }
        // Devices have no known size, so `> /dev/cons` must not try to truncate them.
        if options.truncate && meta.size().is_some() {
            let changes = StatChanges {
                size: Some(0),
                ..Default::default()
            };
            vfs.set_stat(located.node, &changes)?;
        }

        Ok(File {
            path: located.path,
            node: located.node,
            offset: 0,
            mode,
            append: options.append,
        })
    })
}
