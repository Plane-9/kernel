//! Galadriel is the ELF Loader for Plane9.
//!
//! A pure parser: it validates an ELF64 executable and describes what must be
//! placed in memory. It knows nothing about page tables or frames.

#![no_std]

extern crate alloc;

mod error;
mod parser;
mod reader;
mod script;

pub use error::{ElfError, Result};
pub use script::Script;

use alloc::vec::Vec;

use crate::{
    parser::{ElfHeader, ProgramHeader, ProgramHeaderType, read_header, read_program_header},
    reader::BinaryReader,
};

pub const PAGE_SIZE: u64 = 4096;
/// First address that is NOT user space (end of the canonical lower half).
pub const USER_SPACE_END: u64 = 0x0000_8000_0000_0000;

const EHDR_SIZE: u16 = 64;
const PHDR_SIZE: u16 = 56;
const EM_X86_64: u16 = 0x3E;
const ET_EXEC: u16 = 2;
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_TLS: u32 = 7;
const PT_GNU_STACK: u32 = 0x6474_e551;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    pub exec: bool,
}

impl Permissions {
    fn from_bits(bits: u32) -> Self {
        Self {
            exec: bits & 1 != 0,
            write: bits & 2 != 0,
            read: bits & 4 != 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment<'a> {
    pub vaddr: u64,
    pub memsz: u64,
    /// The `filesz` bytes taken from the file. The rest (BSS) must be zeroed.
    pub data: &'a [u8],
    pub perms: Permissions,
}

impl Segment<'_> {
    /// First address past the segment in memory.
    pub fn end(&self) -> u64 {
        self.vaddr + self.memsz // checked during parsing
    }

    /// Number of bytes that must be zero-filled after `data`.
    pub fn bss_size(&self) -> u64 {
        self.memsz - self.data.len() as u64
    }

    /// Page-aligned start of the first page the segment touches.
    pub fn page_start(&self) -> u64 {
        self.vaddr & !(PAGE_SIZE - 1)
    }

    /// Page-aligned end (exclusive) of the last page the segment touches.
    pub fn page_end(&self) -> u64 {
        (self.end() + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessedElf<'a> {
    pub entry_point: u64,
    /// PT_LOAD segments, sorted by `vaddr` and non-overlapping at page granularity.
    pub segments: Vec<Segment<'a>>,
    /// Page-aligned end of the highest segment.
    pub image_end: u64,
    /// True if PT_GNU_STACK asked for an executable stack.
    pub exec_stack: bool,
    pub tls: Option<Tls>,
}

/// The PT_TLS template each thread's thread-local storage starts as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tls {
    pub vaddr: u64,
    /// Bytes copied from the template; the rest up to `memsz` start zeroed.
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

fn validate_header(h: &ElfHeader) -> Result<()> {
    if h.ident[0..4] != [0x7F, b'E', b'L', b'F'] {
        return Err(ElfError::BadMagic);
    }
    if h.ident[4] != 2 {
        return Err(ElfError::UnsupportedClass);
    }
    if h.ident[5] != 1 {
        return Err(ElfError::UnsupportedEndianness);
    }
    if h.ident[6] != 1 || h.version != 1 {
        return Err(ElfError::UnsupportedVersion);
    }
    if h.machine != EM_X86_64 {
        return Err(ElfError::UnsupportedMachine);
    }
    if h.ty != ET_EXEC {
        return Err(ElfError::UnsupportedType);
    }
    if h.ehsize != EHDR_SIZE {
        return Err(ElfError::BadHeaderSize);
    }
    if h.phentsize != PHDR_SIZE {
        return Err(ElfError::BadProgramHeaderTable);
    }
    if h.phnum == 0xFFFF {
        return Err(ElfError::TooManyProgramHeaders);
    }
    Ok(())
}

fn build_segment<'a>(data: &'a [u8], ph: &ProgramHeader) -> Result<Option<Segment<'a>>> {
    if ph.filesz > ph.memsz {
        return Err(ElfError::FileSizeExceedsMemSize);
    }
    if ph.memsz == 0 {
        return Ok(None); // nothing to map
    }

    let end = ph
        .vaddr
        .checked_add(ph.memsz)
        .ok_or(ElfError::SegmentInKernelSpace)?;
    if end > USER_SPACE_END {
        return Err(ElfError::SegmentInKernelSpace);
    }

    if ph.align > 1 && (!ph.align.is_power_of_two() || ph.vaddr % ph.align != ph.offset % ph.align)
    {
        return Err(ElfError::MisalignedSegment);
    }

    let start = usize::try_from(ph.offset).map_err(|_| ElfError::SegmentOutOfBounds)?;
    let len = usize::try_from(ph.filesz).map_err(|_| ElfError::SegmentOutOfBounds)?;
    let file_end = start.checked_add(len).ok_or(ElfError::SegmentOutOfBounds)?;
    let bytes = data
        .get(start..file_end)
        .ok_or(ElfError::SegmentOutOfBounds)?;

    Ok(Some(Segment {
        vaddr: ph.vaddr,
        memsz: ph.memsz,
        data: bytes,
        perms: Permissions::from_bits(ph.flags),
    }))
}

pub fn process_elf(data: &[u8]) -> Result<ProcessedElf<'_>> {
    let mut reader = BinaryReader::new(data);
    let header = read_header(&mut reader).ok_or(ElfError::TooShort)?;
    validate_header(&header)?;

    // The whole program header table must fit in the file.
    let table_start = usize::try_from(header.phoff).map_err(|_| ElfError::BadProgramHeaderTable)?;
    let table_len = usize::from(header.phnum) * usize::from(PHDR_SIZE);
    let table_end = table_start
        .checked_add(table_len)
        .ok_or(ElfError::BadProgramHeaderTable)?;
    if table_end > data.len() {
        return Err(ElfError::BadProgramHeaderTable);
    }
    reader
        .seek(table_start)
        .ok_or(ElfError::BadProgramHeaderTable)?;

    let mut segments = Vec::new();
    let mut exec_stack = false;
    let mut tls = None;

    for _ in 0..header.phnum {
        let ph = read_program_header(&mut reader).ok_or(ElfError::BadProgramHeaderTable)?;
        match ph.ty {
            ProgramHeaderType::Interpreter => return Err(ElfError::HasInterpreter),
            ProgramHeaderType::GnuStack => exec_stack = ph.flags & 1 != 0,
            ProgramHeaderType::Tls => {
                if ph.filesz > ph.memsz || (ph.align > 1 && !ph.align.is_power_of_two()) {
                    return Err(ElfError::BadTls);
                }
                tls = Some(Tls {
                    vaddr: ph.vaddr,
                    filesz: ph.filesz,
                    memsz: ph.memsz,
                    align: ph.align.max(1),
                });
            }
            ProgramHeaderType::Load => {
                if let Some(seg) = build_segment(data, &ph)? {
                    segments.try_reserve(1).map_err(|_| ElfError::OutOfMemory)?;
                    segments.push(seg);
                }
            }
            ProgramHeaderType::Other => {}
        }
    }

    if segments.is_empty() {
        return Err(ElfError::NoLoadableSegments);
    }

    segments.sort_unstable_by_key(|s| s.vaddr);

    for pair in segments.windows(2) {
        if pair[1].page_start() < pair[0].page_end() {
            return Err(ElfError::OverlappingSegments);
        }
    }

    let entry = header.entry;
    let entry_ok = segments
        .iter()
        .any(|s| s.perms.exec && entry >= s.vaddr && entry < s.end());
    if !entry_ok {
        return Err(ElfError::EntryNotExecutable);
    }

    if let Some(tls) = tls {
        let end = tls.vaddr.checked_add(tls.filesz).ok_or(ElfError::BadTls)?;
        let inside = segments
            .iter()
            .any(|s| tls.vaddr >= s.vaddr && end <= s.vaddr + s.data.len() as u64);
        if tls.filesz > 0 && !inside {
            return Err(ElfError::BadTls);
        }
    }

    let image_end = segments.last().map(Segment::page_end).unwrap_or(0);

    Ok(ProcessedElf {
        entry_point: entry,
        segments,
        image_end,
        exec_stack,
        tls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    struct Ph {
        ty: u32,
        flags: u32,
        offset: u64,
        vaddr: u64,
        filesz: u64,
        memsz: u64,
        align: u64,
    }

    fn load(flags: u32, offset: u64, vaddr: u64, filesz: u64, memsz: u64) -> Ph {
        Ph {
            ty: 1,
            flags,
            offset,
            vaddr,
            filesz,
            memsz,
            align: 0x1000,
        }
    }

    fn build(entry: u64, phs: &[Ph], total_len: usize) -> Vec<u8> {
        let mut v = vec![0u8; total_len.max(64 + phs.len() * 56)];
        v[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        v[4] = 2;
        v[5] = 1;
        v[6] = 1;
        v[0x10..0x12].copy_from_slice(&2u16.to_le_bytes());
        v[0x12..0x14].copy_from_slice(&0x3Eu16.to_le_bytes());
        v[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        v[0x18..0x20].copy_from_slice(&entry.to_le_bytes());
        v[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
        v[0x34..0x36].copy_from_slice(&64u16.to_le_bytes());
        v[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
        v[0x38..0x3A].copy_from_slice(&(phs.len() as u16).to_le_bytes());
        for (i, p) in phs.iter().enumerate() {
            let b = 64 + i * 56;
            v[b..b + 4].copy_from_slice(&p.ty.to_le_bytes());
            v[b + 4..b + 8].copy_from_slice(&p.flags.to_le_bytes());
            v[b + 8..b + 16].copy_from_slice(&p.offset.to_le_bytes());
            v[b + 16..b + 24].copy_from_slice(&p.vaddr.to_le_bytes());
            v[b + 24..b + 32].copy_from_slice(&p.vaddr.to_le_bytes()); // paddr
            v[b + 32..b + 40].copy_from_slice(&p.filesz.to_le_bytes());
            v[b + 40..b + 48].copy_from_slice(&p.memsz.to_le_bytes());
            v[b + 48..b + 56].copy_from_slice(&p.align.to_le_bytes());
        }
        v
    }

    fn valid() -> Vec<u8> {
        build(0x40_0078, &[load(5, 0, 0x40_0000, 0x100, 0x100)], 0x100)
    }

    #[test]
    fn parses_minimal() {
        let elf = valid();
        let p = process_elf(&elf).unwrap();
        assert_eq!(p.entry_point, 0x40_0078);
        assert_eq!(p.segments.len(), 1);
        assert_eq!(p.segments[0].data.len(), 0x100);
        assert!(p.segments[0].perms.exec && p.segments[0].perms.read);
        assert_eq!(p.image_end, 0x40_1000);
    }

    #[test]
    fn bss_is_memsz_minus_filesz() {
        let elf = build(
            0x50_0000,
            &[
                load(6, 0, 0x40_0000, 0x100, 0x2000),
                load(5, 0, 0x50_0000, 0x100, 0x100),
            ],
            0x100,
        );
        let p = process_elf(&elf).unwrap();
        assert_eq!(p.segments[0].bss_size(), 0x1F00);
    }

    #[test]
    fn short_file() {
        assert_eq!(process_elf(&valid()[..63]), Err(ElfError::TooShort));
    }

    #[test]
    fn bad_magic() {
        let mut e = valid();
        e[0] = 0;
        assert_eq!(process_elf(&e), Err(ElfError::BadMagic));
    }

    #[test]
    fn filesz_gt_memsz() {
        let e = build(0x40_0078, &[load(5, 0, 0x40_0000, 0x200, 0x100)], 0x300);
        assert_eq!(process_elf(&e), Err(ElfError::FileSizeExceedsMemSize));
    }

    #[test]
    fn segment_past_eof() {
        let e = build(0x40_0078, &[load(5, 0, 0x40_0000, 0x1000, 0x1000)], 0x100);
        assert_eq!(process_elf(&e), Err(ElfError::SegmentOutOfBounds));
    }

    #[test]
    fn offset_overflow() {
        let e = build(
            0x40_0078,
            &[load(5, u64::MAX - 1, 0x40_0000 | 0xFFE, 0x10, 0x10)],
            0x100,
        );
        assert!(process_elf(&e).is_err()); // must not panic
    }

    #[test]
    fn kernel_space() {
        let e = build(
            0xFFFF_8000_0000_0000,
            &[load(5, 0, 0xFFFF_8000_0000_0000, 0x100, 0x100)],
            0x100,
        );
        assert_eq!(process_elf(&e), Err(ElfError::SegmentInKernelSpace));
    }

    #[test]
    fn entry_not_executable() {
        let e = build(0x40_0078, &[load(6, 0, 0x40_0000, 0x100, 0x100)], 0x100);
        assert_eq!(process_elf(&e), Err(ElfError::EntryNotExecutable));
    }

    #[test]
    fn overlapping_pages() {
        let e = build(
            0x40_0078,
            &[
                load(5, 0, 0x40_0000, 0x100, 0x100),
                load(6, 0x800, 0x40_0800, 0x100, 0x100),
            ],
            0x1000,
        );
        assert_eq!(process_elf(&e), Err(ElfError::OverlappingSegments));
    }

    fn tls(offset: u64, vaddr: u64, filesz: u64, memsz: u64) -> Ph {
        Ph {
            ty: 7,
            flags: 4,
            offset,
            vaddr,
            filesz,
            memsz,
            align: 8,
        }
    }

    #[test]
    fn tls_template() {
        let e = build(
            0x40_0078,
            &[
                load(5, 0, 0x40_0000, 0x100, 0x100),
                tls(0x80, 0x40_0080, 0x10, 0x40),
            ],
            0x100,
        );
        let tls = process_elf(&e).unwrap().tls.unwrap();
        assert_eq!(
            (tls.vaddr, tls.filesz, tls.memsz, tls.align),
            (0x40_0080, 0x10, 0x40, 8)
        );
    }

    #[test]
    fn tls_outside_segments() {
        let e = build(
            0x40_0078,
            &[
                load(5, 0, 0x40_0000, 0x100, 0x100),
                tls(0x80, 0x40_00F8, 0x10, 0x10),
            ],
            0x100,
        );
        assert_eq!(process_elf(&e), Err(ElfError::BadTls));
    }

    #[test]
    fn interpreter_rejected() {
        let mut interp = load(4, 0, 0, 0, 0);
        interp.ty = 3;
        let e = build(
            0x40_0078,
            &[load(5, 0, 0x40_0000, 0x100, 0x100), interp],
            0x100,
        );
        assert_eq!(process_elf(&e), Err(ElfError::HasInterpreter));
    }

    #[test]
    fn unknown_types_are_skipped() {
        let mut note = load(4, 0, 0, 0, 0);
        note.ty = 4; // PT_NOTE
        let e = build(
            0x40_0078,
            &[note, load(5, 0, 0x40_0000, 0x100, 0x100)],
            0x100,
        );
        assert!(process_elf(&e).is_ok());
    }

    #[test]
    fn no_loadable() {
        let mut note = load(4, 0, 0, 0, 0);
        note.ty = 4;
        let e = build(0x40_0078, &[note], 0x100);
        assert_eq!(process_elf(&e), Err(ElfError::NoLoadableSegments));
    }

    #[test]
    fn misaligned_segment() {
        let e = build(0x40_0078, &[load(5, 0, 0x40_0800, 0x100, 0x100)], 0x1000);
        assert_eq!(process_elf(&e), Err(ElfError::MisalignedSegment));
    }
}
