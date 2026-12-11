use alloc::string::String;
use core::fmt::Write;

use crate::{
    fs::{self, File, FileSystemError},
    shell::{
        coreutils::helper::{open_input, parse_flags},
        fail,
        io::{self, Status},
    },
};

const COLUMNS: usize = 16;
const PLAIN_COLUMNS: usize = 30;

pub fn xxd(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "xxd", "p")?;
    let operand = match operands.as_slice() {
        [] => "-",
        [operand] => operand,
        _ => fail!("usage: xxd [-p] [FILE]"),
    };
    let file = match open_input(operand) {
        Ok(file) => file,
        Err(err) => fail!("xxd: {}: {}", operand, err),
    };
    let out = match io::file(io::STDOUT) {
        Ok(file) => file,
        Err(err) => fail!("xxd: stdout: {}", err),
    };
    match dump(&file, &out, flags.has('p')) {
        Ok(()) | Err(FileSystemError::BrokenPipe) => Ok(()),
        Err(err) => fail!("xxd: {}: {}", operand, err),
    }
}

fn dump(file: &File, out: &File, plain: bool) -> fs::Result<()> {
    let columns = if plain { PLAIN_COLUMNS } else { COLUMNS };
    let mut line = [0u8; PLAIN_COLUMNS];
    let mut offset = 0u64;
    loop {
        let mut filled = 0;
        while filled < columns {
            let n = file.read(&mut line[filled..columns])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            return Ok(());
        }
        let text = if plain {
            plain_line(&line[..filled])
        } else {
            dump_line(offset, &line[..filled])
        };
        out.write_all(text.as_bytes())?;
        offset += filled as u64;
        if filled < columns {
            return Ok(());
        }
    }
}

fn plain_line(bytes: &[u8]) -> String {
    let mut text = String::new();
    for b in bytes {
        let _ = write!(text, "{:02x}", b);
    }
    text.push('\n');
    text
}

fn dump_line(offset: u64, bytes: &[u8]) -> String {
    let mut text = String::new();
    let _ = write!(text, "{:08x}:", offset);
    for i in 0..COLUMNS {
        if i % 2 == 0 {
            text.push(' ');
        }
        match bytes.get(i) {
            Some(b) => {
                let _ = write!(text, "{:02x}", b);
            }
            None => text.push_str("  "),
        }
    }
    text.push_str("  ");
    for &b in bytes {
        text.push(if b.is_ascii_graphic() || b == b' ' {
            b as char
        } else {
            '.'
        });
    }
    text.push('\n');
    text
}
