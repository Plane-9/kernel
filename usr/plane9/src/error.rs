use abi::errno;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub i64);

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            errno::EPERM => write!(f, "Operation not permitted")?,
            errno::EACCES => write!(f, "Permission denied")?,
            errno::ENOSPC => write!(f, "No space left on device")?,
            errno::ELOOP => write!(f, "Too many levels of symbolic links")?,
            errno::EOPNOTSUPP => write!(f, "Operation not supported")?,
            errno::ENOENT => write!(f, "No such file or directory")?,
            errno::EINTR => write!(f, "Interrupted system call")?,
            errno::EIO => write!(f, "I/O error")?,
            errno::E2BIG => write!(f, "Argument list too long")?,
            errno::ENOEXEC => write!(f, "Exec format error")?,
            errno::EBADF => write!(f, "Bad file descriptor")?,
            errno::ECHILD => write!(f, "No child processes")?,
            errno::EAGAIN => write!(f, "Resource temporarily unavailable")?,
            errno::ENOMEM => write!(f, "Out of memory")?,
            errno::EFAULT => write!(f, "Bad address")?,
            errno::EBUSY => write!(f, "Device or resource busy")?,
            errno::EEXIST => write!(f, "File exists")?,
            errno::ENOTDIR => write!(f, "Not a directory")?,
            errno::EISDIR => write!(f, "Is a directory")?,
            errno::EINVAL => write!(f, "Invalid argument")?,
            errno::EMFILE => write!(f, "Too many open files")?,
            errno::EFBIG => write!(f, "File too large")?,
            errno::ESPIPE => write!(f, "Illegal seek")?,
            errno::EPIPE => write!(f, "Broken pipe")?,
            errno::ENAMETOOLONG => write!(f, "File name too long")?,
            errno::ENOSYS => write!(f, "Function not implemented")?,
            errno::ENOTEMPTY => write!(f, "Directory not empty")?,
            errno::ETIMEDOUT => write!(f, "Timed out")?,
            _ => return write!(f, "Unknown error: {}", self.0),
        }

        write!(f, " (errno {})", self.0)
    }
}

pub type Result<T> = core::result::Result<T, Error>;

impl Error {
    pub const EPERM: Error = Error(errno::EPERM);
    pub const ENOENT: Error = Error(errno::ENOENT);
    pub const EINTR: Error = Error(errno::EINTR);
    pub const EIO: Error = Error(errno::EIO);
    pub const E2BIG: Error = Error(errno::E2BIG);
    pub const ENOEXEC: Error = Error(errno::ENOEXEC);
    pub const EBADF: Error = Error(errno::EBADF);
    pub const ECHILD: Error = Error(errno::ECHILD);
    pub const EAGAIN: Error = Error(errno::EAGAIN);
    pub const ENOMEM: Error = Error(errno::ENOMEM);
    pub const EFAULT: Error = Error(errno::EFAULT);
    pub const EBUSY: Error = Error(errno::EBUSY);
    pub const EEXIST: Error = Error(errno::EEXIST);
    pub const ENOTDIR: Error = Error(errno::ENOTDIR);
    pub const EISDIR: Error = Error(errno::EISDIR);
    pub const EINVAL: Error = Error(errno::EINVAL);
    pub const EMFILE: Error = Error(errno::EMFILE);
    pub const EFBIG: Error = Error(errno::EFBIG);
    pub const ESPIPE: Error = Error(errno::ESPIPE);
    pub const EPIPE: Error = Error(errno::EPIPE);
    pub const ENAMETOOLONG: Error = Error(errno::ENAMETOOLONG);
    pub const ENOSYS: Error = Error(errno::ENOSYS);
    pub const ENOTEMPTY: Error = Error(errno::ENOTEMPTY);
    pub const ETIMEDOUT: Error = Error(errno::ETIMEDOUT);
}

pub(crate) fn check<R: TryFrom<u64>>(ret: i64) -> Result<R> {
    if ret < 0 {
        Err(Error(ret.unsigned_abs() as i64))
    } else {
        R::try_from(ret as u64).map_err(|_| Error(ret))
    }
}
