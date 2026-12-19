use crate::{PT_GNU_STACK, PT_INTERP, PT_LOAD, PT_TLS, reader::BinaryReader};

pub struct ElfHeader {
    pub ident: [u8; 16],
    pub ty: u16,
    pub machine: u16,
    pub version: u32,
    pub entry: u64,
    pub phoff: u64,
    pub ehsize: u16,
    pub phentsize: u16,
    pub phnum: u16,
}

pub enum ProgramHeaderType {
    Load,
    Interpreter,
    GnuStack,
    Tls,
    Other,
}

impl From<u32> for ProgramHeaderType {
    fn from(value: u32) -> Self {
        match value {
            PT_LOAD => Self::Load,
            PT_INTERP => Self::Interpreter,
            PT_GNU_STACK => Self::GnuStack,
            PT_TLS => Self::Tls,
            _ => Self::Other,
        }
    }
}

pub struct ProgramHeader {
    pub ty: ProgramHeaderType,
    pub flags: u32,
    pub offset: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

pub fn read_header(r: &mut BinaryReader) -> Option<ElfHeader> {
    let ident = r.take::<16>()?;
    let ty = r.u16()?;
    let machine = r.u16()?;
    let version = r.u32()?;
    let entry = r.u64()?;
    let phoff = r.u64()?;
    r.skip(8 + 4)?; // shoff, flags
    let ehsize = r.u16()?;
    let phentsize = r.u16()?;
    let phnum = r.u16()?;
    r.skip(6)?; // shentsize, shnum, shstrndx
    Some(ElfHeader {
        ident,
        ty,
        machine,
        version,
        entry,
        phoff,
        ehsize,
        phentsize,
        phnum,
    })
}

pub fn read_program_header(r: &mut BinaryReader) -> Option<ProgramHeader> {
    let ty = ProgramHeaderType::from(r.u32()?);
    let flags = r.u32()?;
    let offset = r.u64()?;
    let vaddr = r.u64()?;
    r.skip(8)?; // paddr
    let filesz = r.u64()?;
    let memsz = r.u64()?;
    let align = r.u64()?;
    Some(ProgramHeader {
        ty,
        flags,
        offset,
        vaddr,
        filesz,
        memsz,
        align,
    })
}
