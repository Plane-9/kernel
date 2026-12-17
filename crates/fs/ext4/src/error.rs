use fsp::FileSystemError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ext4Error {
    BadMagic,
    Corrupt(&'static str),
    Unsupported(&'static str),
    NotFound,
    NotADirectory,
    IsADirectory,
    NotRegularFile,
    NotEmpty,
    AlreadyExists,
    InvalidName,
    InvalidArgument,
    TooManySymlinks,
    ReadOnly,
    NoSpace,
    Stale,
    Io(FileSystemError),
}

impl From<FileSystemError> for Ext4Error {
    fn from(e: FileSystemError) -> Self {
        Self::Io(e)
    }
}

pub type Result<T> = core::result::Result<T, Ext4Error>;

impl From<Ext4Error> for FileSystemError {
    fn from(value: Ext4Error) -> Self {
        match value {
            Ext4Error::BadMagic | Ext4Error::Corrupt(_) => FileSystemError::InvalidData,
            Ext4Error::Unsupported(_) => FileSystemError::Unsupported,
            Ext4Error::NotFound => FileSystemError::NotFound,
            Ext4Error::NotADirectory => FileSystemError::NotADirectory,
            Ext4Error::IsADirectory => FileSystemError::IsADirectory,
            Ext4Error::NotRegularFile | Ext4Error::InvalidArgument => {
                FileSystemError::InvalidArgument
            }
            Ext4Error::NotEmpty => FileSystemError::NotEmpty,
            Ext4Error::AlreadyExists => FileSystemError::AlreadyExists,
            Ext4Error::InvalidName => FileSystemError::InvalidPath,
            Ext4Error::TooManySymlinks => FileSystemError::TooManyRedirects,
            Ext4Error::ReadOnly => FileSystemError::PermissionDenied,
            Ext4Error::NoSpace => FileSystemError::NoSpace,
            Ext4Error::Stale => FileSystemError::Stale,
            Ext4Error::Io(e) => e,
        }
    }
}
