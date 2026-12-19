use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    TooShort,
    BadMagic,
    UnsupportedClass,
    UnsupportedEndianness,
    UnsupportedVersion,
    UnsupportedMachine,
    UnsupportedType,
    BadHeaderSize,
    BadProgramHeaderTable,
    TooManyProgramHeaders,
    SegmentOutOfBounds,
    FileSizeExceedsMemSize,
    SegmentInKernelSpace,
    MisalignedSegment,
    OverlappingSegments,
    EntryNotExecutable,
    HasInterpreter,
    NoLoadableSegments,
    OutOfMemory,
    BadTls,
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::TooShort => "file too short to contain an ELF header",
            Self::BadMagic => "bad ELF magic",
            Self::UnsupportedClass => "not a 64-bit ELF",
            Self::UnsupportedEndianness => "not a little-endian ELF",
            Self::UnsupportedVersion => "unsupported ELF version",
            Self::UnsupportedMachine => "not an x86-64 ELF",
            Self::UnsupportedType => "not a static executable (ET_EXEC)",
            Self::BadHeaderSize => "unexpected ELF header size",
            Self::BadProgramHeaderTable => "malformed program header table",
            Self::TooManyProgramHeaders => "extended program header count not supported",
            Self::SegmentOutOfBounds => "segment data lies outside the file",
            Self::FileSizeExceedsMemSize => "segment file size exceeds memory size",
            Self::SegmentInKernelSpace => "segment lies outside user address space",
            Self::MisalignedSegment => "segment offset/vaddr not congruent to its alignment",
            Self::OverlappingSegments => "segments overlap (at page granularity)",
            Self::EntryNotExecutable => "entry point is not inside an executable segment",
            Self::HasInterpreter => "dynamic executables (PT_INTERP) are not supported",
            Self::NoLoadableSegments => "no loadable segments",
            Self::OutOfMemory => "not enough memory to process the ELF",
            Self::BadTls => "TLS template not inside a loadable segment",
        };
        f.write_str(msg)
    }
}

pub type Result<T, E = ElfError> = core::result::Result<T, E>;
