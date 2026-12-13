use plane9_abi::errno;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub i64);

pub type Result<T> = core::result::Result<T, Error>;

impl Error {
    pub const EPERM: Error = Error(errno::EPERM);
    pub const ENOENT: Error = Error(errno::ENOENT);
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
}

pub(crate) fn check<R: TryFrom<u64>>(ret: i64) -> Result<R> {
    if ret < 0 {
        Err(Error(ret.unsigned_abs() as i64))
    } else {
        R::try_from(ret as u64).map_err(|_| Error(ret))
    }
}
