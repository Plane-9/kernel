use alloc::{format, vec::Vec};

use crate::{
    fs::FileSystemError,
    shell::{
        coreutils::helper::{open_input, parse_flags},
        fail,
        io::{self, Status},
    },
};

struct LineState {
    number: u64,
    previous_blank: bool,
}

/// With no files, or `-`, copies stdin to stdout until end of file (Ctrl+D on the console).
pub fn cat(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "cat", "nbsE")?;
    let stdout = match io::file(io::STDOUT) {
        Ok(file) => file,
        Err(err) => fail!("cat: stdout: {}", err),
    };
    let by_line = flags.has('n') || flags.has('b') || flags.has('s') || flags.has('E');
    let operands: &[&str] = if operands.is_empty() {
        &["-"]
    } else {
        &operands
    };

    // Line numbers run on across files, as in GNU cat.
    let mut state = LineState {
        number: 0,
        previous_blank: false,
    };
    let mut status = Ok(());
    for operand in operands {
        let copied = open_input(operand).and_then(|file| {
            if !by_line {
                return io::copy(&file, &stdout).map(|_| ());
            }
            while let Some(line) = io::read_line_bytes(&file)? {
                let blank = line == b"\n";
                if flags.has('s') && blank && state.previous_blank {
                    continue;
                }
                state.previous_blank = blank;
                let mut text = Vec::new();
                if flags.has('b') && !blank || flags.has('n') && !flags.has('b') {
                    state.number += 1;
                    text.extend_from_slice(format!("{:>6}\t", state.number).as_bytes());
                }
                match line.strip_suffix(b"\n") {
                    Some(body) if flags.has('E') => {
                        text.extend_from_slice(body);
                        text.extend_from_slice(b"$\n");
                    }
                    _ => text.extend_from_slice(&line),
                }
                stdout.write_all(&text)?;
            }
            Ok(())
        });
        match copied {
            Ok(()) => {}
            // The reader is gone, as in `cat /dev/random | head`: stop quietly.
            Err(FileSystemError::BrokenPipe) => return status,
            Err(err) => status = Err(io::report(format_args!("cat: {}: {}", operand, err))),
        }
    }
    status
}
