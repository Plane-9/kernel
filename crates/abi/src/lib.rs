#![no_std]

pub mod sysnum {
    /// EXIT(code, flags, word, addr, len): ends the process, or with `exit_flags::THREAD` only
    /// the caller. `word` and `addr`, `len` are read only with `CLEAR`, `UNMAP` and `NOTE`
    pub const EXIT: u64 = 0;
    /// WRITE(fd, buf, buf_len, offset)
    pub const WRITE: u64 = 1;
    /// READ(fd, buf, buf_len, offset)
    pub const READ: u64 = 2;
    /// OPEN(path_ptr, path_len, flags, mode): `mode` is for a file this creates, and is read
    /// only with `open_flags::MODE`; without it the file gets 0644
    pub const OPEN: u64 = 3;
    /// CLOSE(fd)
    pub const CLOSE: u64 = 4;
    /// BRK(addr)
    pub const BRK: u64 = 5;
    /// SPAWN(spawn_args_ptr) -> pid; see `SpawnArgs`
    pub const SPAWN: u64 = 6;
    /// SEEK(fd, offset, whence) -> new position: moves the file position to `offset`
    /// (an i64) counted from `whence`, one of `seek_whence`
    pub const SEEK: u64 = 7;
    /// CREATE(path_ptr, path_len, args_ptr, args_len) -> (-EEXIST | 0); the arguments are
    /// NUL-separated: `file [size [mode]]`, `dir [mode]`, `sym target` or
    /// `att provider [args]`, with the mode in octal
    pub const CREATE: u64 = 8;
    /// REMOVE(path_ptr, path_len)
    pub const REMOVE: u64 = 9;
    /// READSYM(path_ptr, path_len, buf_ptr) -> (-ENOENT | sym_len)
    pub const READSYM: u64 = 10;
    /// PIPE(fds_ptr, flags); the only flag is `open_flags::CLOEXEC`
    pub const PIPE: u64 = 13;
    /// STAT(path_ptr, path_len, stat_ptr)
    pub const STAT: u64 = 15;
    /// FSTAT(fd, stat_ptr)
    pub const FSTAT: u64 = 16;
    /// RENAME(old_path_ptr, old_path_len, new_path_ptr, new_path_len)
    pub const RENAME: u64 = 17;
    /// YIELD()
    pub const YIELD: u64 = 19;
    /// SLEEP(ms)
    pub const SLEEP: u64 = 20;
    /// DEFFSP(name_ptr, name_len) -> (-EPERM | -EEXIST | chan_fd): only for the superuser
    pub const DEFFSP: u64 = 22;
    /// FSYNC(fd)
    pub const FSYNC: u64 = 23;
    /// MMAP(len, prot) -> addr: maps `len` bytes of zeroed memory, rounded up to pages,
    /// with `mmap_prot` permissions
    pub const MMAP: u64 = 24;
    /// MUNMAP(addr, len): unmaps the pages of [addr, addr+len) that MMAP mapped
    pub const MUNMAP: u64 = 25;
    /// RFORK(flags, stack, tls) -> pid; `stack` is where an RFMEM child starts, and `tls` its
    /// thread pointer with `RFTLS`
    pub const RFORK: u64 = 26;
    /// EXEC(path_ptr, path_len, args_ptr, args_len, env_ptr, env_len) -> (-ENOEXEC | noreturn);
    /// like SPAWN, runs a file that starts with `#!` with the interpreter its first line names
    pub const EXEC: u64 = 27;
    /// SETSTAT(path_ptr, path_len, changes_ptr): applies a `StatChanges`
    pub const SETSTAT: u64 = 28;
    /// FUTEX(addr, op, value, timeout_ns): `futex_ops::WAIT` sleeps while the u32 at `addr`
    /// holds `value`, for at most `timeout_ns` (`u64::MAX`: no limit), and may return early;
    /// `futex_ops::WAKE` wakes up to `value` waiters and returns how many
    pub const FUTEX: u64 = 29;
    /// NOTIFY(handler): notes start `handler(saved, note_ptr, note_len)` instead of ending
    /// the process; 0 restores that. The note `kill` always ends it. The handler must not return: it ends with NOTED
    pub const NOTIFY: u64 = 30;
    /// NOTED(saved): resumes what the note interrupted, `saved` being the handler's first
    /// argument; a syscall it interrupted fails with EINTR
    pub const NOTED: u64 = 31;
    /// TLS(addr): makes `addr` the caller's thread pointer, the FS base
    pub const TLS: u64 = 32;
    /// CLOCK(id) -> nanoseconds of the clock `id`, one of `clock_id`
    pub const CLOCK: u64 = 33;
    /// POLL(fds, nfds, timeout_ms) -> ready: blocks until one of the `PollFd`s is ready,
    /// or for `timeout_ms` (`u64::MAX`: forever)
    pub const POLL: u64 = 34;
    /// FDFLAGS(fd, flags) -> old `fd_flags`; `u64::MAX` only reads them
    pub const FDFLAGS: u64 = 35;
    /// FSETSTAT(fd, changes_ptr): SETSTAT on an open file; changing the size takes a
    /// descriptor open for writing
    pub const FSETSTAT: u64 = 36;
    /// NOTEACT(note_ptr, note_len, action) -> old action: what the process does with a note,
    /// one of `note_actions`; `u64::MAX` only reads it
    pub const NOTEACT: u64 = 37;
}

/// READ and WRITE at this offset use the file position.
/// Any other offset moves the position there first.
pub const CURRENT_OFFSET: u64 = u64::MAX;

/// Where a SEEK offset counts from.
pub mod seek_whence {
    pub const SET: u64 = 0;
    pub const CUR: u64 = 1;
    pub const END: u64 = 2;
}

pub mod errno {
    pub const EPERM: i64 = 1;
    pub const ENOENT: i64 = 2;
    pub const EINTR: i64 = 4;
    pub const EIO: i64 = 5;
    pub const E2BIG: i64 = 7;
    pub const ENOEXEC: i64 = 8;
    pub const EBADF: i64 = 9;
    pub const ECHILD: i64 = 10;
    pub const EAGAIN: i64 = 11;
    pub const ENOMEM: i64 = 12;
    pub const EACCES: i64 = 13;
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
    pub const ENOSPC: i64 = 28;
    pub const ESPIPE: i64 = 29;
    pub const EPIPE: i64 = 32;
    pub const ENAMETOOLONG: i64 = 36;
    pub const ENOSYS: i64 = 38;
    pub const ENOTEMPTY: i64 = 39;
    pub const ELOOP: i64 = 40;
    pub const EOPNOTSUPP: i64 = 95;
    pub const ETIMEDOUT: i64 = 110;
}

pub mod open_flags {
    pub const READ: u64 = 1;
    pub const WRITE: u64 = 2;
    pub const CREATE: u64 = 4;
    pub const TRUNC: u64 = 8;
    pub const APPEND: u64 = 16;
    pub const EXCL: u64 = 32;
    pub const CLOEXEC: u64 = 64;
    /// OPEN has a `mode` argument
    pub const MODE: u64 = 128;
}

pub mod fd_flags {
    pub const CLOEXEC: u64 = 1;
}

/// Descriptors are below this.
pub const MAX_FDS: usize = 1024;

/// Strings are NUL-terminated and follow each other. `fdmap` holds (parent_fd, child_fd)
/// pairs of `u64`; with `fdmap_len` = 0 bytes the child gets every descriptor that is not
/// close-on-exec.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpawnArgs {
    /// `size_of::<SpawnArgs>()`
    pub size: u64,
    pub path: u64,
    pub path_len: u64,
    pub args: u64,
    pub args_len: u64,
    pub env: u64,
    pub env_len: u64,
    pub fdmap: u64,
    pub fdmap_len: u64,
}

pub mod futex_ops {
    pub const WAIT: u64 = 0;
    pub const WAKE: u64 = 1;
}

pub mod clock_id {
    /// Since the Unix epoch
    pub const REALTIME: u64 = 0;
    /// Since boot
    pub const MONOTONIC: u64 = 1;
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PollFd {
    /// Ignored if negative
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

const _: () = assert!(core::mem::size_of::<PollFd>() == 8);

/// The bits of `PollFd`; `ERR`, `HUP` and `NVAL` are reported even if not asked for.
pub mod poll_events {
    pub const IN: i16 = 0x01;
    pub const OUT: i16 = 0x04;
    pub const ERR: i16 = 0x08;
    pub const HUP: i16 = 0x10;
    pub const NVAL: i16 = 0x20;
}

pub mod mmap_prot {
    pub const READ: u64 = 1;
    pub const WRITE: u64 = 2;
    /// Not with WRITE
    pub const EXEC: u64 = 4;
}

/// After envp a program finds (key, value) pairs, ended by `END`.
pub mod aux {
    pub const END: u64 = 0;
    /// Address of the PT_TLS template
    pub const TLS: u64 = 1;
    /// Bytes of the template to copy; the rest of TLS_SIZE starts zeroed
    pub const TLS_FILE_SIZE: u64 = 2;
    pub const TLS_SIZE: u64 = 3;
    pub const TLS_ALIGN: u64 = 4;
}

pub mod exit_flags {
    pub const THREAD: u64 = 1;
    /// With `THREAD`: zero the u32 at `word` and futex-wake it
    pub const CLEAR: u64 = 2;
    /// With `THREAD`: unmap `addr`, `len`, which may hold the caller's stack
    pub const UNMAP: u64 = 4;
    /// End the process as if the note at `addr`, `len` had killed it
    pub const NOTE: u64 = 8;
}

pub mod note_actions {
    /// Run the handler, or end the process without one; `child`, `winch`, `urgent`,
    /// `continue`, `tstp`, `ttin` and `ttou` do nothing
    pub const DEFAULT: u64 = 0;
    /// Do nothing, also after EXEC
    pub const IGNORE: u64 = 1;
    /// Run the handler, also for the notes that do nothing by default
    pub const CATCH: u64 = 2;
}

pub mod rfork_flags {
    /// Create a new process
    pub const RFPROC: u64 = 1;
    /// Copy the parent's FD table; without it, the table is shared
    pub const RFFD: u64 = 2;
    /// Copy the parent's NS
    pub const RFNS: u64 = 4;
    /// The child cannot be waited for, and leaves no exit status
    pub const RFNOWAIT: u64 = 8;
    /// Start a thread of this process instead: it shares everything, and cannot be
    /// combined with RFFD or RFNS
    pub const RFMEM: u64 = 16;
    /// Start a new note group, led by the child, instead of joining the parent's
    pub const RFNOTEG: u64 = 32;
    /// With `RFMEM`: start the thread with `tls` as its thread pointer
    pub const RFTLS: u64 = 64;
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
    pub uid: u32,
    pub gid: u32,
}

/// The fields of `StatChanges` to apply.
pub mod setstat {
    pub const MODE: u32 = 1;
    pub const UID: u32 = 2;
    pub const GID: u32 = 4;
    pub const SIZE: u32 = 8;
    pub const MTIME: u32 = 16;
    pub const ALL: u32 = 31;
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatChanges {
    pub mask: u32,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub mtime: u64,
}

const _: () = assert!(core::mem::size_of::<StatChanges>() == 32);

pub mod kind {
    pub const FILE: u32 = 1;
    pub const DIR: u32 = 2;
    pub const SYMLINK: u32 = 3;
    pub const ATTACHMENT: u32 = 4;
    pub const DEVICE: u32 = 5;
    pub const PIPE: u32 = 6;
}

const _: () = assert!(core::mem::size_of::<Stat>() == 64);

pub const NAME_MAX: usize = 255;
pub const NOTE_MAX: usize = 128;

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
