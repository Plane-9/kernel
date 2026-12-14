#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;

use plane9::{
    entry, env,
    fs::File,
    io::{Stdin, Stdout},
    println,
    sys::exit,
};

pub struct Args<'a> {
    pub number: bool,
    pub number_nonblank: bool,
    pub squeeze_blank: bool,
    pub show_ends: bool,
    pub show_tabs: bool,
    pub show_nonprinting: bool,
    pub files: Vec<&'a str>,
}

pub fn parse<'a>(argv: impl Iterator<Item = &'a str>) -> Args<'a> {
    let mut args = Args {
        number: false,
        number_nonblank: false,
        squeeze_blank: false,
        show_ends: false,
        show_tabs: false,
        show_nonprinting: false,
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
                "Usage: cat [OPTION]... [FILE]...\n\
                 Concatenate FILE(s) to standard output.\n\n\
                 Options:\n\
                 -n, --number             Number all output lines\n\
                 -b, --number-nonblank    Number non-empty lines\n\
                 -s, --squeeze-blank      Suppress repeated blank lines\n\
                 -E, --show-ends          Display $ at line endings\n\
                 -T, --show-tabs          Display tabs as ^I\n\
                 -A, --show-all           Equivalent to -vET\n\
                 -v, --show-nonprinting   Display non-printing characters\n\
                 -u                       Ignored\n\
                 -h, --help                Display this help\n\
                 --version                 Display version"
            );
            exit(0);
        }

        if arg == "--version" {
            println!("cat 1.0.0");
            exit(0);
        }

        if arg == "-n" || arg == "--number" {
            args.number = true;
            continue;
        }

        if arg == "-b" || arg == "--number-nonblank" {
            args.number_nonblank = true;
            continue;
        }

        if arg == "-s" || arg == "--squeeze-blank" {
            args.squeeze_blank = true;
            continue;
        }

        if arg == "-E" || arg == "--show-ends" {
            args.show_ends = true;
            continue;
        }

        if arg == "-T" || arg == "--show-tabs" {
            args.show_tabs = true;
            continue;
        }

        if arg == "-v" || arg == "--show-nonprinting" {
            args.show_nonprinting = true;
            continue;
        }

        if arg == "-A" || arg == "--show-all" {
            args.show_nonprinting = true;
            args.show_ends = true;
            args.show_tabs = true;
            continue;
        }

        if arg == "-u" {
            continue;
        }

        // Combined short options, e.g. -nE or -vET.
        if arg.starts_with('-') && arg.len() > 2 && !arg.starts_with("--") {
            for option in arg[1..].bytes() {
                match option {
                    b'n' => args.number = true,
                    b'b' => args.number_nonblank = true,
                    b's' => args.squeeze_blank = true,
                    b'E' => args.show_ends = true,
                    b'T' => args.show_tabs = true,
                    b'v' => args.show_nonprinting = true,
                    b'A' => {
                        args.show_nonprinting = true;
                        args.show_ends = true;
                        args.show_tabs = true;
                    }
                    b'u' => {}
                    _ => {
                        println!("cat: invalid option '-{}'", option as char);
                        exit(2);
                    }
                }
            }

            continue;
        }

        if arg.starts_with('-') && arg != "-" {
            println!("cat: invalid option '{}'", arg);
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

    let mut state = State::new();

    if args.files.is_empty() {
        let stdin = Stdin;

        if copy(|buf| stdin.read(buf), &mut stdout, &args, &mut state).is_err() {
            exit(1);
        }

        return;
    }

    let mut failed = false;

    for path in &args.files {
        if *path == "-" {
            let stdin = Stdin;

            if copy(|buf| stdin.read(buf), &mut stdout, &args, &mut state).is_err() {
                failed = true;
            }

            continue;
        }

        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(_) => {
                let _ = stdout.write(b"cat: ");
                let _ = stdout.write(path.as_bytes());
                let _ = stdout.write(b": cannot open file\n");

                failed = true;
                continue;
            }
        };

        if copy(|buf| file.read(buf), &mut stdout, &args, &mut state).is_err() {
            let _ = stdout.write(b"cat: ");
            let _ = stdout.write(path.as_bytes());
            let _ = stdout.write(b": read error\n");

            failed = true;
        }
    }

    if failed {
        exit(1);
    }
}

/// State preserved across multiple input files.
struct State {
    line_number: usize,
    at_line_start: bool,
    previous_blank: bool,
}

impl State {
    fn new() -> Self {
        Self {
            line_number: 1,
            at_line_start: true,
            previous_blank: false,
        }
    }
}

/// Copy input while applying the requested transformations.
fn copy<R, E>(mut read: R, stdout: &mut Stdout, args: &Args, state: &mut State) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut buffer = [0u8; 512];

    loop {
        let n = read(&mut buffer).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        for &byte in &buffer[..n] {
            // Suppress consecutive blank lines.
            if byte == b'\n' && args.squeeze_blank && state.at_line_start && state.previous_blank {
                continue;
            }

            if state.at_line_start {
                if args.number_nonblank || args.number {
                    if !args.number_nonblank || byte != b'\n' {
                        write_number(stdout, state.line_number)?;
                        state.line_number += 1;
                    }
                }

                state.previous_blank = byte == b'\n';
                state.at_line_start = false;
            }

            if byte == b'\n' {
                if args.show_ends {
                    stdout.write(b"$").map_err(|_| ())?;
                }

                stdout.write(b"\n").map_err(|_| ())?;

                state.at_line_start = true;
                state.previous_blank = state.previous_blank && byte == b'\n';
                continue;
            }

            if byte == b'\t' && args.show_tabs {
                stdout.write(b"^I").map_err(|_| ())?;
                continue;
            }

            if args.show_nonprinting {
                write_visible(stdout, byte)?;
            } else {
                stdout.write(&[byte]).map_err(|_| ())?;
            }
        }
    }

    Ok(())
}

/// Write a line number in cat's conventional format.
fn write_number(stdout: &mut Stdout, number: usize) -> Result<(), ()> {
    let mut digits = [0u8; 20];
    let mut n = number;
    let mut pos = digits.len();

    if n == 0 {
        pos -= 1;
        digits[pos] = b'0';
    } else {
        while n > 0 {
            pos -= 1;
            digits[pos] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }

    // Six-character right-aligned number field.
    for _ in digits.len() - pos..6 {
        stdout.write(b" ").map_err(|_| ())?;
    }

    stdout.write(&digits[pos..]).map_err(|_| ())?;
    stdout.write(b"\t").map_err(|_| ())?;

    Ok(())
}

/// Display non-printing characters using caret notation.
fn write_visible(stdout: &mut Stdout, byte: u8) -> Result<(), ()> {
    match byte {
        0..=8 | 11..=31 => {
            stdout.write(&[b'^', byte + 64]).map_err(|_| ())?;
        }

        127 => {
            stdout.write(b"^?").map_err(|_| ())?;
        }

        128..=159 => {
            stdout.write(b"M-^").map_err(|_| ())?;
            stdout.write(&[byte - 64]).map_err(|_| ())?;
        }

        160..=255 => {
            stdout.write(b"M-").map_err(|_| ())?;
            stdout.write(&[byte - 128]).map_err(|_| ())?;
        }

        _ => {
            stdout.write(&[byte]).map_err(|_| ())?;
        }
    }

    Ok(())
}
