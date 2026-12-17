#![no_std]

pub mod sysnum {
    /// EXIT(code)
    pub const EXIT: u64 = 0;
    /// WRITE(fd, buf, buf_len)
    pub const WRITE: u64 = 1;
    /// READ(fd, buf, buf_len)
    pub const READ: u64 = 2;
    /// OPEN(path_ptr, path_len, flags)
    pub const OPEN: u64 = 3;
    /// CLOSE(fd)
    pub const CLOSE: u64 = 4;
    /// BRK(addr)
    pub const BRK: u64 = 5;
    /// SPAWN(path_ptr, path_len, args_ptr, args_len, fdmap_ptr, fdmap_len) -> pid
    /// fdmap is an array of (child_fd, parent_fd) pairs. fdmap_len = 0 inherits all fds.
    pub const SPAWN: u64 = 6;
    /// WAIT(pid, status_ptr, flags) -> pid
    /// pid = -1 waits for any child, status_ptr is optional, flags is reserved (0).
    pub const WAIT: u64 = 7;
    /// CREATE(path_ptr, path_len, args_ptr, args_len) -> (-EEXIST | 0)
    pub const CREATE: u64 = 8;
    /// REMOVE(path_ptr, path_len)
    pub const REMOVE: u64 = 9;
    /// SEEK(fd, offset, whence) -> new_offset
    pub const SEEK: u64 = 10;
    /// DUP(fd) -> new_fd
    pub const DUP: u64 = 11;
    /// DUP2(old_fd, new_fd)
    pub const DUP2: u64 = 12;
    /// PIPE(fds_ptr)
    pub const PIPE: u64 = 13;
    /// CHDIR(path_ptr, path_len)
    pub const CHDIR: u64 = 14;
    /// STAT(path_ptr, path_len, stat_ptr)
    pub const STAT: u64 = 15;
    /// FSTAT(fd, stat_ptr)
    pub const FSTAT: u64 = 16;
    /// RENAME(old_path_ptr, old_path_len, new_path_ptr, new_path_len)
    pub const RENAME: u64 = 17;
    /// GETPID() -> pid
    pub const GETPID: u64 = 18;
    /// YIELD()
    pub const YIELD: u64 = 19;
    /// SLEEP(ms)
    pub const SLEEP: u64 = 20;
    /// KILL(pid, reason)
    pub const KILL: u64 = 21;
    /// DEFFSP(name_ptr, name_len, chan_fd) -> (-EEXIST | 0)
    pub const DEFFSP: u64 = 22;
    /// FSYNC(fd)
    pub const FSYNC: u64 = 23;
    /// RESERVED
    pub const MMAP: u64 = 24;
    /// RESERVED
    pub const MUNMAP: u64 = 25;
    /// RFORK(flags) -> pid
    pub const RFORK: u64 = 26;
    /// EXEC(path_ptr, path_len, args_ptr, args_len) -> (-ENOEXEC | noreturn)
    pub const EXEC: u64 = 27;
    /// CHMOD(path_ptr, path_len, mode)
    pub const CHMOD: u64 = 28;
}

pub mod errno {
    pub const EPERM: i64 = 1;
    pub const ENOENT: i64 = 2;
    pub const EIO: i64 = 5;
    pub const E2BIG: i64 = 7;
    pub const ENOEXEC: i64 = 8;
    pub const EBADF: i64 = 9;
    pub const ECHILD: i64 = 10;
    pub const EAGAIN: i64 = 11;
    pub const ENOMEM: i64 = 12;
    pub const EFAULT: i64 = 14;
    pub const EBUSY: i64 = 16;
    pub const EEXIST: i64 = 17;
    pub const EXDEV: i64 = 18;
    pub const ENODEV: i64 = 19;
    pub const ENOTDIR: i64 = 20;
    pub const EISDIR: i64 = 21;
    pub const EINVAL: i64 = 22;
    pub const EMFILE: i64 = 24;
    pub const EFBIG: i64 = 27;
    pub const ESPIPE: i64 = 29;
    pub const EPIPE: i64 = 32;
    pub const ENAMETOOLONG: i64 = 36;
    pub const ENOSYS: i64 = 38;
    pub const ENOTEMPTY: i64 = 39;
}

pub mod open_flags {
    pub const READ: u64 = 1;
    pub const WRITE: u64 = 2;
    pub const CREATE: u64 = 4;
    pub const TRUNC: u64 = 8;
    pub const APPEND: u64 = 16;
    pub const EXCL: u64 = 32;
}

pub mod wait_flags {
    pub const NOHANG: u64 = 1;
}

pub mod rfork_flags {
    /// Create a new process
    pub const RFPROC: u64 = 1;
    /// Copy the parent's FD table
    pub const RFFD: u64 = 2;
    /// Copy the parent's NS
    pub const RFNS: u64 = 4;
    /// Do not wait for the child
    pub const RFNOWAIT: u64 = 8;
}

pub mod whence {
    pub const SET: u64 = 0;
    pub const CUR: u64 = 1;
    pub const END: u64 = 2;
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stat {
    pub struct_size: u32,
    pub kind: u32,
    pub size: u64,
    pub mode: u32,
    pub nlink: u32,
    pub ino: u64,
    pub dev: u64,
    pub mtime: u64,
    pub ctime: u64,
}

pub mod kind {
    pub const FILE: u32 = 1;
    pub const DIR: u32 = 2;
    pub const SYMLINK: u32 = 3;
    pub const ATTACHMENT: u32 = 4;
    pub const DEVICE: u32 = 5;
    pub const PIPE: u32 = 6;
}

const _: () = assert!(core::mem::size_of::<Stat>() == 56);

pub const NAME_MAX: usize = 255;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DirEntry {
    pub kind: u32,
    pub name_len: u32,
    pub size: u64,
    pub ino: u64,
    pub name: [u8; NAME_MAX + 1],
}

const _: () = assert!(core::mem::size_of::<DirEntry>() == 280);
