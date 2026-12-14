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

/// Command-line arguments.
pub struct Args<'a> {
    pub lines: usize,
    pub bytes: Option<usize>,
    pub quiet: bool,
    pub verbose: bool,
    pub files: Vec<&'a str>,
}

pub fn parse<'a>(argv: impl Iterator<Item = &'a str>) -> Args<'a> {
    let mut args = Args {
        lines: 10,
        bytes: None,
        quiet: false,
        verbose: false,
        files: Vec::new(),
    };

    let mut argv = argv.peekable();

    while let Some(arg) = argv.next() {
        if arg == "--" {
            args.files.extend(argv);
            break;
        }

        if arg == "--help" || arg == "-h" {
            println!(
                "Usage: head [OPTION]... [FILE]...\n\
                 Display the first 10 lines of each FILE.\n\n\
                 Options:\n\
                 -n, --lines NUM    Output the first NUM lines\n\
                 -c, --bytes NUM    Output the first NUM bytes\n\
                 -q, --quiet        Never output headers\n\
                 -v, --verbose      Always output headers\n\
                 -h, --help         Display this help\n\
                 --version          Display version"
            );
            exit(0);
        }

        if arg == "--version" {
            println!("head 1.0.0");
            exit(0);
        }

        if arg == "-q" || arg == "--quiet" {
            args.quiet = true;
            continue;
        }

        if arg == "-v" || arg == "--verbose" {
            args.verbose = true;
            continue;
        }

        let option = if arg.starts_with("--lines=") {
            Some((&arg[7..], false))
        } else if arg.starts_with("--bytes=") {
            Some((&arg[8..], true))
        } else if arg == "-n" || arg == "--lines" {
            let value = argv.next().unwrap_or_else(|| {
                println!("head: option '{}' requires an argument", arg);
                exit(2);
            });
            Some((value, false))
        } else if arg == "-c" || arg == "--bytes" {
            let value = argv.next().unwrap_or_else(|| {
                println!("head: option '{}' requires an argument", arg);
                exit(2);
            });
            Some((value, true))
        } else if arg.starts_with("-n") && arg.len() > 2 {
            Some((&arg[2..], false))
        } else if arg.starts_with("-c") && arg.len() > 2 {
            Some((&arg[2..], true))
        } else {
            None
        };

        if let Some((value, byte_mode)) = option {
            let value = value.strip_prefix('=').unwrap_or(value);

            let count = match value.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    println!("head: invalid number of items: '{}'", value);
                    exit(2);
                }
            };

            if byte_mode {
                args.bytes = Some(count);
            } else {
                args.lines = count;
                args.bytes = None;
            }

            continue;
        }

        if arg.starts_with('-') && arg != "-" {
            println!("head: invalid option '{}'", arg);
            exit(2);
        }

        args.files.push(arg);
    }

    args
}

entry!(main);

fn main() {
    let args = parse(env::args().skip(1));
    let mut stdout = Stdout;

    if args.files.is_empty() {
        let stdin = Stdin;

        if display(
            |buf| stdin.read(buf),
            &mut stdout,
            args.lines,
            args.bytes,
        ).is_err() {
            exit(1);
        }

        return;
    }

    let multiple = args.files.len() > 1;

    for (index, path) in args.files.iter().enumerate() {
        if args.verbose || (multiple && !args.quiet) {
            if index > 0 {
                let _ = stdout.write(b"\n");
            }

            let _ = stdout.write(b"==> ");
            let _ = stdout.write(path.as_bytes());
            let _ = stdout.write(b" <==\n");
        }

        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(_) => {
                let _ = stdout.write(b"head: cannot open '");
                let _ = stdout.write(path.as_bytes());
                let _ = stdout.write(b"'\n");
                continue;
            }
        };

        if display(
            |buf| file.read(buf),
            &mut stdout,
            args.lines,
            args.bytes,
        ).is_err() {
            let _ = stdout.write(b"head: error reading '");
            let _ = stdout.write(path.as_bytes());
            let _ = stdout.write(b"'\n");
        }
    }
}

/// Output the first NUM lines or bytes from a reader.
fn display<R, E>(
    mut read: R,
    stdout: &mut Stdout,
    lines: usize,
    bytes: Option<usize>,
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut buffer = [0u8; 512];
    let mut remaining = bytes.unwrap_or(lines);
    let byte_mode = bytes.is_some();

    if remaining == 0 {
        return Ok(());
    }

    loop {
        let count = read(&mut buffer).map_err(|_| ())?;

        if count == 0 {
            break;
        }

        let mut output_len = count;

        if byte_mode {
            if count >= remaining {
                output_len = remaining;
                remaining = 0;
            } else {
                remaining -= count;
            }
        } else {
            for (i, byte) in buffer[..count].iter().enumerate() {
                if *byte == b'\n' {
                    remaining -= 1;

                    if remaining == 0 {
                        output_len = i + 1;
                        break;
                    }
                }
            }
        }

        stdout.write(&buffer[..output_len]).map_err(|_| ())?;

        if remaining == 0 {
            break;
        }
    }

    Ok(())
}
