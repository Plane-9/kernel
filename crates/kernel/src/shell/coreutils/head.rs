use crate::{
    fs::{self, File, FileSystemError},
    shell::{
        coreutils::{
            helper::open_input,
            tail::{Amount, Unit, header, parse_args},
        },
        fail,
        io::{self, Status},
    },
};

pub fn head(args: &[&str]) -> Status {
    let parsed = parse_args(args, "head", false)?;
    let out = match io::file(io::STDOUT) {
        Ok(file) => file,
        Err(err) => fail!("head: stdout: {}", err),
    };
    let mut status = Ok(());
    let mut shown = None;
    for (i, operand) in parsed.operands.iter().enumerate() {
        let file = match open_input(operand) {
            Ok(file) => file,
            Err(err) => {
                status = Err(io::report(format_args!(
                    "head: cannot open '{}' for reading: {}",
                    operand, err
                )));
                continue;
            }
        };
        let copied = if parsed.headers {
            header(&out, &parsed.operands, i, &mut shown)
        } else {
            Ok(())
        }
        .and_then(|_| copy_head(&file, &out, parsed.amount));
        match copied {
            Ok(()) => {}
            Err(FileSystemError::BrokenPipe) => return status,
            Err(err) => status = Err(io::report(format_args!("head: {}: {}", operand, err))),
        }
    }
    status
}

fn copy_head(file: &File, out: &File, amount: Amount) -> fs::Result<()> {
    let mut left = amount.count;
    let mut buf = [0u8; 512];
    while left > 0 {
        // Bytes never read past the amount; lines read past it at most within a chunk.
        let want = match amount.unit {
            Unit::Bytes => buf.len().min(usize::try_from(left).unwrap_or(usize::MAX)),
            Unit::Lines => buf.len(),
        };
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        let take = match amount.unit {
            Unit::Bytes => n,
            Unit::Lines => {
                let mut end = n;
                for (i, &b) in buf[..n].iter().enumerate() {
                    if b == b'\n' {
                        left -= 1;
                        if left == 0 {
                            end = i + 1;
                            break;
                        }
                    }
                }
                end
            }
        };
        if let Unit::Bytes = amount.unit {
            left -= n as u64;
        }
        out.write_all(&buf[..take])?;
    }
    Ok(())
}
