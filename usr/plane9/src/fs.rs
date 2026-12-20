pub use abi::StatChanges;
use abi::{DirEntry as RawEntry, NAME_MAX, Stat, kind, open_flags as of, seek_whence, setstat};
use alloc::{string::String, vec::Vec};

use crate::{
    error::{Error, Result},
    path::{self, Path},
    raw,
};

pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    pub truncate: bool,
    pub append: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Self {
            read: false,
            write: false,
            create: false,
            truncate: false,
            append: false,
        }
    }

    fn bits(&self) -> u64 {
        let mut f = 0;
        if self.read {
            f |= of::READ;
        }
        if self.write {
            f |= of::WRITE;
        }
        if self.create {
            f |= of::CREATE;
        }
        if self.truncate {
            f |= of::TRUNC;
        }
        if self.append {
            f |= of::APPEND;
        }
        f
    }

    pub fn read(mut self, read: bool) -> Self {
        self.read = read;
        self
    }

    pub fn write(mut self, write: bool) -> Self {
        self.write = write;
        self
    }

    pub fn create(mut self, create: bool) -> Self {
        self.create = create;
        self
    }

    pub fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }

    pub fn append(mut self, append: bool) -> Self {
        self.append = append;
        self
    }

    pub fn open<P: AsRef<Path>>(self, path: P) -> Result<File> {
        let path = path::absolute(path)?;
        let fd = raw::open(path.as_ref().as_str(), self.bits())?;
        Ok(File::new(fd))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
    Current(i64),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct File {
    pub fd: u64,
}

impl File {
    pub(crate) fn new(fd: u64) -> Self {
        Self { fd }
    }

    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        OpenOptions::new().read(true).open(path)
    }

    pub fn create<P: AsRef<Path>>(path: P) -> Result<Self> {
        raw::create(path.as_ref().as_str(), &["file"])?;
        Ok(File::open(path)?)
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let n = raw::read(self.fd, buf)?;
        Ok(n)
    }

    pub fn read_to_end(&self, buf: &mut Vec<u8>) -> Result<usize> {
        let mut total = 0;
        loop {
            let mut tmp = [0u8; 4096];
            let n = self.read(&mut tmp)?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            total += n;
        }
        Ok(total)
    }

    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        let n = raw::write(self.fd, buf)?;
        Ok(n)
    }

    /// Reads from `offset`, leaving the file position after the bytes read.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize> {
        raw::read_at(self.fd, buf, offset)
    }

    /// Writes at `offset`, leaving the file position after the bytes written.
    pub fn write_at(&self, buf: &[u8], offset: u64) -> Result<usize> {
        raw::write_at(self.fd, buf, offset)
    }

    pub fn seek(&self, pos: SeekFrom) -> Result<u64> {
        let (offset, whence) = match pos {
            SeekFrom::Start(offset) => (
                i64::try_from(offset).map_err(|_| Error::EINVAL)?,
                seek_whence::SET,
            ),
            SeekFrom::Current(delta) => (delta, seek_whence::CUR),
            SeekFrom::End(delta) => (delta, seek_whence::END),
        };
        raw::seek(self.fd, offset, whence)
    }

    pub fn stream_position(&self) -> Result<u64> {
        self.seek(SeekFrom::Current(0))
    }

    pub fn metadata(&self) -> Result<Metadata> {
        let stat = raw::fstat(self.fd)?;
        Ok(Metadata(stat))
    }

    pub fn sync_all(&self) -> Result<()> {
        raw::fsync(self.fd)
    }

    pub fn fd(&self) -> u64 {
        self.fd
    }

    pub fn close(self) -> Result<()> {
        raw::close(self.fd)?;
        Ok(())
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = raw::close(self.fd);
    }
}

impl core::fmt::Write for File {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write(s.as_bytes()).map_err(|_| core::fmt::Error)?;
        Ok(())
    }
}

pub fn read<P: AsRef<Path>>(path: P) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

pub fn read_to_string<P: AsRef<Path>>(path: P) -> Result<String> {
    let bytes = read(path)?;
    String::from_utf8(bytes).map_err(|_| Error::EINVAL)
}

pub fn write<P: AsRef<Path>>(path: P, buf: &[u8]) -> Result<usize> {
    let file = File::create(path)?;
    let n = file.write(buf)?;
    Ok(n)
}

pub fn create_dir<P: AsRef<Path>>(path: P) -> Result<()> {
    raw::create(path.as_ref().as_str(), &["dir"])
}

pub fn create_dir_all<P: AsRef<Path>>(path: P) -> Result<()> {
    let path = path.as_ref();
    if path.as_str().is_empty() {
        return Err(Error::EINVAL);
    }
    let components = path.as_str().split('/');
    let mut current_path = String::new();
    for component in components {
        if component.is_empty() {
            continue;
        }
        current_path.push('/');
        current_path.push_str(component);
        match create_dir(&current_path) {
            Ok(_) => {}
            Err(Error::EEXIST) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn symlink<P: AsRef<Path>, L: AsRef<Path>>(path: P, target: L) -> Result<()> {
    raw::create(path.as_ref().as_str(), &["sym", target.as_ref().as_str()])
}

pub fn attach<P: AsRef<Path>>(path: P, spec: &str) -> Result<()> {
    let rest = spec.strip_prefix("//:").ok_or(Error::EINVAL)?;
    let (provider, args) = rest.split_once("/:").unwrap_or((rest, ""));
    if provider.is_empty() || provider.contains('/') {
        return Err(Error::EINVAL);
    }
    let path = path::absolute(path)?;
    raw::create(path.as_str(), &["att", provider, args])
}

pub fn hardlink<P: AsRef<Path>, L: AsRef<Path>>(path: P, target: L) -> Result<()> {
    raw::create(path.as_ref().as_str(), &["hard", target.as_ref().as_str()])
}

pub fn remove_file<P: AsRef<Path>>(path: P) -> Result<()> {
    raw::remove(path.as_ref().as_str())
}
pub fn remove_dir<P: AsRef<Path>>(path: P) -> Result<()> {
    raw::remove(path.as_ref().as_str())
}

pub fn rename<F: AsRef<Path>, T: AsRef<Path>>(from: F, to: T) -> Result<()> {
    raw::rename(from.as_ref().as_str(), to.as_ref().as_str())
}

pub struct ReadDir {
    file: File,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

pub fn read_dir<P: AsRef<Path>>(path: P) -> Result<ReadDir> {
    let file = File::open(path)?;
    Ok(ReadDir {
        file,
        buf: Vec::new(),
        pos: 0,
        done: false,
    })
}

pub struct DirEntry {
    name: String,
    kind: u32,
    size: u64,
}

impl DirEntry {
    pub fn file_name(&self) -> &str {
        &self.name
    }
    pub fn is_dir(&self) -> bool {
        self.kind == kind::DIR
    }
    pub fn is_file(&self) -> bool {
        self.kind == kind::FILE
    }
    pub fn is_symlink(&self) -> bool {
        self.kind == kind::SYMLINK
    }
    pub fn is_attachment(&self) -> bool {
        self.kind == kind::ATTACHMENT
    }
    pub fn len(&self) -> u64 {
        self.size
    }
}

impl Iterator for ReadDir {
    type Item = Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        const REC: usize = core::mem::size_of::<RawEntry>();
        if self.pos + REC > self.buf.len() {
            if self.done {
                return None;
            }
            // Refill: read a batch of whole records (16 at a time).
            self.buf.resize(REC * 16, 0);
            self.pos = 0;
            match self.file.read(&mut self.buf) {
                Ok(0) => {
                    self.done = true;
                    self.buf.clear();
                    return None;
                }
                Ok(n) => self.buf.truncate(n),
                Err(e) => {
                    self.done = true;
                    return Some(Err(e));
                }
            }
            if self.buf.len() % REC != 0 {
                self.done = true;
                return Some(Err(Error::EINVAL));
            }
        }
        // Copy the record out instead of casting: the Vec's alignment is only 1.
        let raw: RawEntry =
            unsafe { core::ptr::read_unaligned(self.buf[self.pos..].as_ptr() as *const RawEntry) };
        self.pos += REC;

        let len = (raw.name_len as usize).min(NAME_MAX);
        let name = match core::str::from_utf8(&raw.name[..len]) {
            Ok(s) => String::from(s),
            Err(_) => return Some(Err(Error::EINVAL)),
        };
        Some(Ok(DirEntry {
            name,
            kind: raw.kind,
            size: raw.size,
        }))
    }
}

pub struct Permissions(u32);

pub struct PermissionsBits {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl Permissions {
    pub fn from_mode(mode: u32) -> Self {
        Self(mode & 0o777)
    }

    pub fn mode(&self) -> u32 {
        self.0
    }

    fn bits(&self, shift: u32) -> PermissionsBits {
        let bits = self.0 >> shift;
        PermissionsBits {
            read: bits & 0o4 != 0,
            write: bits & 0o2 != 0,
            execute: bits & 0o1 != 0,
        }
    }

    pub fn owner(&self) -> PermissionsBits {
        self.bits(6)
    }

    pub fn group(&self) -> PermissionsBits {
        self.bits(3)
    }

    pub fn other(&self) -> PermissionsBits {
        self.bits(0)
    }
}

pub struct Metadata(Stat);

impl Metadata {
    pub fn len(&self) -> u64 {
        self.0.size
    }

    pub fn is_dir(&self) -> bool {
        self.0.kind == kind::DIR
    }
    pub fn is_file(&self) -> bool {
        self.0.kind == kind::FILE
    }
    pub fn is_symlink(&self) -> bool {
        self.0.kind == kind::SYMLINK
    }
    pub fn is_attachment(&self) -> bool {
        self.0.kind == kind::ATTACHMENT
    }

    pub fn permissions(&self) -> Permissions {
        Permissions::from_mode(self.0.mode)
    }

    pub fn uid(&self) -> u32 {
        self.0.uid
    }

    pub fn gid(&self) -> u32 {
        self.0.gid
    }

    /// Last modification, in Unix seconds; 0 when the provider doesn't track it.
    pub fn modified(&self) -> u64 {
        self.0.mtime
    }
}

/// Applies the fields of `changes` that its mask names.
pub fn set_stat<P: AsRef<Path>>(path: P, changes: &StatChanges) -> Result<()> {
    let path = path::absolute(path)?;
    raw::setstat(path.as_str(), changes)
}

pub fn set_permissions<P: AsRef<Path>>(path: P, perms: Permissions) -> Result<()> {
    set_stat(
        path,
        &StatChanges {
            mask: setstat::MODE,
            mode: perms.mode(),
            ..Default::default()
        },
    )
}

/// Only sys may change the owner; the owner may also move a file into one of their groups.
pub fn set_owner<P: AsRef<Path>>(path: P, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
    let mut changes = StatChanges::default();
    if let Some(uid) = uid {
        changes.mask |= setstat::UID;
        changes.uid = uid;
    }
    if let Some(gid) = gid {
        changes.mask |= setstat::GID;
        changes.gid = gid;
    }
    set_stat(path, &changes)
}

pub fn set_modified<P: AsRef<Path>>(path: P, secs: u64) -> Result<()> {
    set_stat(
        path,
        &StatChanges {
            mask: setstat::MTIME,
            mtime: secs,
            ..Default::default()
        },
    )
}

pub fn metadata<P: AsRef<Path>>(path: P) -> Result<Metadata> {
    let stat = raw::stat(path.as_ref().as_str())?;
    Ok(Metadata(stat))
}
