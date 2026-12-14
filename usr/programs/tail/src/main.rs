#![no_std]
#![no_main]

extern crate alloc;

use alloc::{
    collections::VecDeque,
    vec::Vec,
};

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
    pub from_start: bool,
    pub quiet: bool,
    pub verbose: bool,
    pub files: Vec<&'a str>,
}

pub fn parse<'a>(argv: impl Iterator<Item = &'a str>) -> Args<'a> {
    let mut args = Args {
        lines: 10,
        bytes: None,
        from_start: false,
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
                "Usage: tail [OPTION]... [FILE]...\n\
                 Display the last 10 lines of each FILE.\n\n\
                 Options:\n\
                 -n, --lines NUM    Output the last NUM lines\n\
                                    +NUM: start at line NUM\n\
                 -c, --bytes NUM    Output the last NUM bytes\n\
                                    +NUM: start at byte NUM\n\
                 -q, --quiet        Never output headers\n\
                 -v, --verbose      Always output headers\n\
                 -h, --help         Display this help\n\
                 --version          Display version"
            );
            exit(0);
        }

        if arg == "--version" {
            println!("tail 1.0.0");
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

        let option = if let Some(value) = arg.strip_prefix("--lines=") {
            Some((value, false))
        } else if let Some(value) = arg.strip_prefix("--bytes=") {
            Some((value, true))
        } else if arg == "-n" || arg == "--lines" {
            let value = argv.next().unwrap_or_else(|| {
                println!("tail: option '{}' requires an argument", arg);
                exit(2);
            });
            Some((value, false))
        } else if arg == "-c" || arg == "--bytes" {
            let value = argv.next().unwrap_or_else(|| {
                println!("tail: option '{}' requires an argument", arg);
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

            args.from_start = value.starts_with('+');

            let value = value.strip_prefix('+').unwrap_or(value);

            let count = match value.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    println!("tail: invalid number of items: '{}'", value);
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
            println!("tail: invalid option '{}'", arg);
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
            args.from_start,
        ).is_err() {
            exit(1);
        }

        return;
    }

    let multiple = args.files.len() > 1;
    let mut failed = false;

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
                let _ = stdout.write(b"tail: cannot open '");
                let _ = stdout.write(path.as_bytes());
                let _ = stdout.write(b"'\n");

                failed = true;
                continue;
            }
        };

        if display(
            |buf| file.read(buf),
            &mut stdout,
            args.lines,
            args.bytes,
            args.from_start,
        ).is_err() {
            let _ = stdout.write(b"tail: error reading '");
            let _ = stdout.write(path.as_bytes());
            let _ = stdout.write(b"'\n");

            failed = true;
        }
    }

    if failed {
        exit(1);
    }
}

/// Output the last NUM lines or bytes from a reader.
///
/// When `from_start` is true, output starts at the specified
/// line or byte instead.
fn display<R, E>(
    mut read: R,
    stdout: &mut Stdout,
    lines: usize,
    bytes: Option<usize>,
    from_start: bool,
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut buffer = [0u8; 512];

    // Byte mode.
    if let Some(count) = bytes {
        if from_start {
            return copy_from_start(
                &mut read,
                stdout,
                count.saturating_sub(1),
            );
        }

        return tail_bytes(
            &mut read,
            stdout,
            count,
        );
    }

    // Line mode.
    if from_start {
        return copy_from_start_lines(
            &mut read,
            stdout,
            lines.saturating_sub(1),
        );
    }

    tail_lines(
        &mut read,
        stdout,
        lines,
        &mut buffer,
    )
}

/// Output the last NUM bytes using a circular buffer.
fn tail_bytes<R, E>(
    read: &mut R,
    stdout: &mut Stdout,
    count: usize,
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    if count == 0 {
        return Ok(());
    }

    let mut buffer = [0u8; 512];
    let mut ring = VecDeque::new();

    loop {
        let n = read(&mut buffer).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        for &byte in &buffer[..n] {
            ring.push_back(byte);

            if ring.len() > count {
                ring.pop_front();
            }
        }
    }

    let (first, second) = ring.as_slices();

    stdout.write(first).map_err(|_| ())?;
    stdout.write(second).map_err(|_| ())?;

    Ok(())
}

/// Output the last NUM lines.
///
/// Stores only the last NUM lines in memory.
fn tail_lines<R, E>(
    read: &mut R,
    stdout: &mut Stdout,
    count: usize,
    buffer: &mut [u8],
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    if count == 0 {
        return Ok(());
    }

    let mut ring: VecDeque<Vec<u8>> = VecDeque::new();
    let mut current = Vec::new();

    loop {
        let n = read(buffer).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        for &byte in &buffer[..n] {
            current.push(byte);

            if byte == b'\n' {
                ring.push_back(core::mem::take(&mut current));

                if ring.len() > count {
                    ring.pop_front();
                }
            }
        }
    }

    // Include the final line if it doesn't end with '\n'.
    if !current.is_empty() {
        ring.push_back(current);

        if ring.len() > count {
            ring.pop_front();
        }
    }

    for line in &ring {
        stdout.write(line).map_err(|_| ())?;
    }

    Ok(())
}

/// Copy everything after skipping NUM bytes.
fn copy_from_start<R, E>(
    read: &mut R,
    stdout: &mut Stdout,
    mut skip: usize,
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut buffer = [0u8; 512];

    loop {
        let n = read(&mut buffer).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        let skipped = core::cmp::min(skip, n);
        skip -= skipped;

        if skipped < n {
            stdout.write(&buffer[skipped..n]).map_err(|_| ())?;
        }
    }

    Ok(())
}

/// Copy everything starting at line NUM.
fn copy_from_start_lines<R, E>(
    read: &mut R,
    stdout: &mut Stdout,
    mut skip: usize,
) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut buffer = [0u8; 512];

    loop {
        let n = read(&mut buffer).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        let mut start = 0;

        if skip > 0 {
            for (i, &byte) in buffer[..n].iter().enumerate() {
                if byte == b'\n' {
                    skip -= 1;

                    if skip == 0 {
                        start = i + 1;
                        break;
                    }
                }
            }
        }

        if skip == 0 {
            stdout.write(&buffer[start..n]).map_err(|_| ())?;
        }
    }

    Ok(())
}
