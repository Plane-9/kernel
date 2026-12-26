#![no_std]
#![no_main]

extern crate alloc;

use alloc::{vec, vec::Vec};

use plane9::{
    entry, env,
    fs::File,
    io::{Stdin, Stdout},
    println,
    sys::exit,
};

/// How much is read, and at least how much is written, at a time.
const BUFFER_SIZE: usize = 64 * 1024;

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
    let stdout = Stdout;

    let mut state = State::new();

    if args.files.is_empty() {
        let stdin = Stdin;

        if copy(|buf| stdin.read(buf), &args, &mut state).is_err() {
            exit(1);
        }

        return;
    }

    let mut failed = false;

    for path in &args.files {
        if *path == "-" {
            let stdin = Stdin;

            if copy(|buf| stdin.read(buf), &args, &mut state).is_err() {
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

        if copy(|buf| file.read(buf), &args, &mut state).is_err() {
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

impl Args<'_> {
    /// Whether the output is the same as the input.
    fn is_plain(&self) -> bool {
        !(self.number
            || self.number_nonblank
            || self.squeeze_blank
            || self.show_ends
            || self.show_tabs
            || self.show_nonprinting)
    }
}

/// Standard output, written in large pieces.
struct Output {
    pending: Vec<u8>,
}

impl Output {
    fn write(&mut self, data: &[u8]) -> Result<(), ()> {
        self.pending.extend_from_slice(data);
        if self.pending.len() >= BUFFER_SIZE {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ()> {
        let result = write_all(&self.pending);
        self.pending.clear();
        result
    }
}

fn write_all(mut data: &[u8]) -> Result<(), ()> {
    while !data.is_empty() {
        match Stdout.write(data) {
            Ok(0) | Err(_) => return Err(()),
            Ok(n) => data = &data[n..],
        }
    }
    Ok(())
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
fn copy<R, E>(mut read: R, args: &Args, state: &mut State) -> Result<(), ()>
where
    R: FnMut(&mut [u8]) -> Result<usize, E>,
{
    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut output = Output {
        pending: Vec::new(),
    };

    loop {
        let n = read(&mut buffer).map_err(|_| ())?;

        if n == 0 {
            break;
        }

        if args.is_plain() {
            write_all(&buffer[..n])?;
            continue;
        }

        for &byte in &buffer[..n] {
            // Suppress consecutive blank lines.
            if byte == b'\n' && args.squeeze_blank && state.at_line_start && state.previous_blank {
                continue;
            }

            if state.at_line_start {
                if args.number_nonblank || args.number {
                    if !args.number_nonblank || byte != b'\n' {
                        write_number(&mut output, state.line_number)?;
                        state.line_number += 1;
                    }
                }

                state.previous_blank = byte == b'\n';
                state.at_line_start = false;
            }

            if byte == b'\n' {
                if args.show_ends {
                    output.write(b"$")?;
                }

                output.write(b"\n")?;

                state.at_line_start = true;
                state.previous_blank = state.previous_blank && byte == b'\n';
                continue;
            }

            if byte == b'\t' && args.show_tabs {
                output.write(b"^I")?;
                continue;
            }

            if args.show_nonprinting {
                write_visible(&mut output, byte)?;
            } else {
                output.write(&[byte])?;
            }
        }
        // Before reading more, since that may wait for the keyboard.
        output.flush()?;
    }

    Ok(())
}

/// Write a line number in cat's conventional format.
fn write_number(output: &mut Output, number: usize) -> Result<(), ()> {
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
        output.write(b" ")?;
    }

    output.write(&digits[pos..])?;
    output.write(b"\t")?;

    Ok(())
}

/// Display non-printing characters using caret notation.
fn write_visible(output: &mut Output, byte: u8) -> Result<(), ()> {
    match byte {
        0..=8 | 11..=31 => {
            output.write(&[b'^', byte + 64])?;
        }

        127 => {
            output.write(b"^?")?;
        }

        128..=159 => {
            output.write(b"M-^")?;
            output.write(&[byte - 64])?;
        }

        160..=255 => {
            output.write(b"M-")?;
            output.write(&[byte - 128])?;
        }

        _ => {
            output.write(&[byte])?;
        }
    }

    Ok(())
}
