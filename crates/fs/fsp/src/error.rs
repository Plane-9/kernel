#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSystemError {
    NotFound,
    AlreadyExists,
    InvalidPath,
    PermissionDenied,
    IoError,
    UnknownError,
    Unsupported,
    NotADirectory,
    IsADirectory,
    NotEmpty,
    Stale,
    UnknownProvider,
    TooManyRedirects,
    WouldBlock,
    InvalidArgument,
    UnexpectedEof,
    WriteZero,
    /// Not enough memory or storage to complete the operation.
    NoSpace,
    /// The data is not in the expected format, e.g. a file read as text is not UTF-8.
    InvalidData,
    /// Writing to a pipe whose read end is closed.
    BrokenPipe,
    CrossFsp,
    OutOfBounds,
    /// The task was killed while it waited.
    Interrupted,
}

impl core::fmt::Display for FileSystemError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            FileSystemError::NotFound => "no such file or directory",
            FileSystemError::AlreadyExists => "already exists",
            FileSystemError::InvalidPath => "invalid path",
            FileSystemError::PermissionDenied => "permission denied",
            FileSystemError::IoError => "input/output error",
            FileSystemError::UnknownError => "unknown error",
            FileSystemError::Unsupported => "operation not supported",
            FileSystemError::NotADirectory => "not a directory",
            FileSystemError::IsADirectory => "is a directory",
            FileSystemError::NotEmpty => "directory not empty",
            FileSystemError::Stale => "stale node",
            FileSystemError::UnknownProvider => "unknown filesystem provider",
            FileSystemError::TooManyRedirects => "too many levels of symlinks or attachments",
            FileSystemError::WouldBlock => "operation would block",
            FileSystemError::InvalidArgument => "invalid argument",
            FileSystemError::UnexpectedEof => "unexpected end of file",
            FileSystemError::WriteZero => "write accepted no data",
            FileSystemError::NoSpace => "no space left",
            FileSystemError::InvalidData => "invalid data",
            FileSystemError::BrokenPipe => "broken pipe",
            FileSystemError::CrossFsp => "cross-fsp link",
            FileSystemError::OutOfBounds => "out of bounds",
            FileSystemError::Interrupted => "interrupted",
        })
    }
}

pub type Result<T> = core::result::Result<T, FileSystemError>;
