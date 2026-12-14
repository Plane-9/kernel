#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;

use plane9::{
    entry, env, println,
    io::{Stdin, Stdout},
    fs::File,
    sys::exit,
};

const DEFAULT_COLS: usize = 16;

pub struct Args<'a> {
    pub length: Option<usize>,
    pub offset: usize,
    pub cols: usize,
    pub group: usize,
    pub plain: bool,
    pub uppercase: bool,
    pub files: Vec<&'a str>,
}

pub fn parse<'a>(argv: impl Iterator<Item = &'a str>) -> Args<'a> {
    let mut args = Args {
        length: None,
        offset: 0,
        cols: DEFAULT_COLS,
        group: 2,
        plain: false,
        uppercase: false,
        files: Vec::new(),
    };

    let mut argv = argv.peekable();

    while let Some(arg) = argv.next() {
        if arg == "--" {
            args.files.extend(argv);
            break;
        }

        if arg == "-h" || arg == "--help" {
            println!(
                "Usage: xxd [OPTION]... [FILE]\n\
                 Make a hex dump or reverse it back to binary.\n\n\
                 Options:\n\
                 -l NUM    Stop after NUM bytes\n\
                 -s NUM    Start at byte offset NUM\n\
                 -c NUM    NUM bytes per line (default 16)\n\
                 -g NUM    Group bytes by NUM\n\
                 -p        Plain hex output\n\
                 -u        Uppercase hex output\n\
                 -h        Display this help\n\
                 --version Display version"
            );
            exit(0);
        }

        if arg == "--version" {
            println!("xxd 1.0.0");
            exit(0);
        }

        if arg == "-p" {
            args.plain = true;
            continue;
        }

        if arg == "-u" {
            args.uppercase = true;
            continue;
        }

        let option = if arg == "-l" || arg == "-s" || arg == "-c" || arg == "-g" {
            let value = argv.next().unwrap_or_else(|| {
                println!("xxd: option '{}' requires an argument", arg);
                exit(2);
            });

            Some((arg, value))
        } else if arg.starts_with("-l")
            || arg.starts_with("-s")
            || arg.starts_with("-c")
            || arg.starts_with("-g")
        {
            let (option, value) = arg.split_at(2);
            Some((option, value))
        } else {
            None
        };

        if let Some((option, value)) = option {
            let value = value.strip_prefix('=').unwrap_or(value);

            let value = if option == "-s" {
                value.strip_prefix('+').unwrap_or(value)
            } else {
                value
            };

            let number = match parse_number(value) {
                Some(n) => n,
                None => {
                    println!("xxd: invalid number '{}'", value);
                    exit(2);
                }
            };

            match option {
                "-l" => args.length = Some(number),
                "-s" => args.offset = number,
                "-c" => args.cols = number,
                "-g" => args.group = number,
                _ => {}
            }

            continue;
        }

        if arg.starts_with('-') && arg != "-" {
            println!("xxd: invalid option '{}'", arg);
            exit(2);
        }

        args.files.push(arg);
    }

    if args.cols == 0 || args.group == 0 {
        println!("xxd: columns and group size must be greater than zero");
        exit(2);
    }

    args
}

fn parse_number(value: &str) -> Option<usize> {
    let value = value.trim();

    if let Some(hex) = value.strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        usize::from_str_radix(hex, 16).ok()
    } else {
        value.parse().ok()
    }
}

entry!(main);

fn main() {
    let args = parse(env::args().skip(1));
    let mut stdout = Stdout;

    if args.files.is_empty() {
        let stdin = Stdin;

        if dump(
            |buf| stdin.read(buf),
            &mut stdout,
            &args,
        ).is_err() {
            exit(1);
        }

        return;
    }

    let mut failed = false;

    for path in &args.files {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(_) => {
                let _ = stdout.write(b"xxd: cannot open '");
                let _ = stdout.write(path.as_bytes());
                let _ = stdout.write(b"'\n");

                failed = true;
                continue;
            }
        };

        if dump(
            |buf| file.read(buf),
            &mut stdout,
            &args,
        ).is_err() {
            let _ = stdout.write(b"xxd: error reading '");
            let _ = stdout.write(path.as_bytes());
            let _ = stdout.write(b"'\n");

            failed = true;
        }
    }

    if failed {
        exit(1);
    }
}

/// Read input and produce a hexadecimal dump.
fn dump<R, E>(
    mut read: R,
    stdout: &mut Stdout,
    args: &Args,
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut input = [0u8; 512];
    let mut line = alloc::vec::Vec::with_capacity(args.cols);

    let mut offset = args.offset;
    let mut remaining = args.length.unwrap_or(usize::MAX);

    // Skip the requested initial offset.
    let mut skip = args.offset;

    loop {
        let n = read(&mut input).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        let mut start = 0;

        if skip > 0 {
            let skipped = core::cmp::min(skip, n);
            skip -= skipped;
            start = skipped;
        }

        for &byte in &input[start..n] {
            if remaining == 0 {
                break;
            }

            line.push(byte);
            remaining -= 1;

            if line.len() == args.cols {
                print_line(stdout, &line, offset, args)?;
                offset += line.len();
                line.clear();
            }
        }

        if remaining == 0 {
            break;
        }
    }

    if !line.is_empty() {
        print_line(stdout, &line, offset, args)?;
    }

    Ok(())
}

/// Print one hexadecimal dump line.
fn print_line(
    stdout: &mut Stdout,
    data: &[u8],
    offset: usize,
    args: &Args,
) -> Result<(), ()> {
    if args.plain {
        for (i, byte) in data.iter().enumerate() {
            if i > 0 && i % args.group == 0 {
                stdout.write(b" ").map_err(|_| ())?;
            }

            write_hex(stdout, *byte, args.uppercase)?;
        }

        stdout.write(b"\n").map_err(|_| ())?;
        return Ok(());
    }

    // Offset.
    write_offset(stdout, offset, args.uppercase)?;

    stdout.write(b": ").map_err(|_| ())?;

    // Hexadecimal representation.
    for i in 0..args.cols {
        if i < data.len() {
            write_hex(stdout, data[i], args.uppercase)?;
        } else {
            stdout.write(b"  ").map_err(|_| ())?;
        }

        if (i + 1) % args.group == 0 {
            stdout.write(b" ").map_err(|_| ())?;
        }
    }

    stdout.write(b" ").map_err(|_| ())?;

    // ASCII representation.
    stdout.write(b"|").map_err(|_| ())?;

    for &byte in data {
        let character = if (0x20..=0x7e).contains(&byte) {
            byte
        } else {
            b'.'
        };

        stdout.write(&[character]).map_err(|_| ())?;
    }

    stdout.write(b"|\n").map_err(|_| ())?;

    Ok(())
}

/// Write a two-digit hexadecimal byte.
fn write_hex(
    stdout: &mut Stdout,
    byte: u8,
    uppercase: bool,
) -> Result<usize, ()> {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";

    let digits = if uppercase { UPPER } else { LOWER };

    stdout.write(&[
        digits[(byte >> 4) as usize],
        digits[(byte & 0x0f) as usize],
    ]).map_err(|_| ())
}

/// Write an eight-digit hexadecimal offset.
fn write_offset(
    stdout: &mut Stdout,
    offset: usize,
    uppercase: bool,
) -> Result<(), ()> {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";

    let digits = if uppercase { UPPER } else { LOWER };

    for shift in (0..8).rev() {
        let nibble = (offset >> (shift * 4)) & 0xf;
        stdout.write(&[digits[nibble]]).map_err(|_| ())?;
    }

    Ok(())
}
