use plane9_abi::errno;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub i64);

pub type Result<T> = core::result::Result<T, Error>;

impl Error {
    pub const ENOENT: Error = Error(errno::ENOENT);
    pub const EIO: Error = Error(errno::EIO);
    pub const EBADF: Error = Error(errno::EBADF);
    pub const ENOMEM: Error = Error(errno::ENOMEM);
    pub const EFAULT: Error = Error(errno::EFAULT);
    pub const EINVAL: Error = Error(errno::EINVAL);
    pub const EMFILE: Error = Error(errno::EMFILE);
    pub const ENOSYS: Error = Error(errno::ENOSYS);
}

pub(crate) fn check(ret: i64) -> Result<u64> {
    if ret < 0 {
        Err(Error(-ret))
    } else {
        Ok(ret as u64)
    }
}
