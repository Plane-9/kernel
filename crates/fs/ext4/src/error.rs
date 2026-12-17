use fsp::FileSystemError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ext4Error {
    BadMagic,
    Corrupt(&'static str),
    Unsupported(u32),
    UnsupportedInode(u32),
    NotADirectory,
    NotFound,
    TooManySymlinks,
    NoSpace,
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
            Ext4Error::Unsupported(_) | Ext4Error::UnsupportedInode(_) => {
                FileSystemError::Unsupported
            }
            Ext4Error::NotFound => FileSystemError::NotFound,
            Ext4Error::NotADirectory => FileSystemError::NotADirectory,
            Ext4Error::TooManySymlinks => FileSystemError::TooManyRedirects,
            Ext4Error::NoSpace => FileSystemError::NoSpace,
            Ext4Error::Io(e) => e,
        }
    }
}
