use alloc::{collections::VecDeque, sync::Arc, vec::Vec};

use crate::{
    fs::{self, File, FileSystemError},
    shell::{
        coreutils::helper::open_input,
        fail,
        io::{self, Failed, Status},
    },
    task, time,
};

/// How often `-f` looks for new data.
const FOLLOW_INTERVAL: u64 = time::TICKS_PER_SECOND / 10;

#[derive(Clone, Copy)]
pub(super) enum Unit {
    Lines,
    Bytes,
}

#[derive(Clone, Copy)]
pub(super) struct Amount {
    pub unit: Unit,
    pub count: u64,
    pub from_start: bool,
}

/// Options shared with `head`.
pub(super) struct Parsed<'a> {
    pub amount: Amount,
    pub headers: bool,
    pub follow: bool,
    pub operands: Vec<&'a str>,
}

pub(super) fn parse_args<'a>(
    args: &[&'a str],
    name: &str,
    can_follow: bool,
) -> Result<Parsed<'a>, Failed> {
    let mut amount = Amount {
        unit: Unit::Lines,
        count: 10,
        from_start: false,
    };
    let mut quiet = false;
    let mut verbose = false;
    let mut follow = false;
    let mut operands = Vec::new();
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        if arg == "--" {
            operands.extend(rest.by_ref().copied());
            break;
        }
        let Some(group) = arg.strip_prefix('-').filter(|g| !g.is_empty()) else {
            operands.push(arg);
            continue;
        };
        // Old style `-5`.
        if group.bytes().all(|b| b.is_ascii_digit()) {
            amount = parse_amount(group, Unit::Lines, name)?;
            continue;
        }
        for (i, flag) in group.char_indices() {
            match flag {
                'q' => (quiet, verbose) = (true, false),
                'v' => (quiet, verbose) = (false, true),
                'f' if can_follow => follow = true,
                'n' | 'c' => {
                    let unit = if flag == 'n' {
                        Unit::Lines
                    } else {
                        Unit::Bytes
                    };
                    // The value is the rest of the group (`-n5`) or the next argument.
                    let inline = &group[i + 1..];
                    let value = if inline.is_empty() {
                        match rest.next() {
                            Some(value) => *value,
                            None => fail!("{}: option requires an argument -- '{}'", name, flag),
                        }
                    } else {
                        inline
                    };
                    amount = parse_amount(value, unit, name)?;
                    break;
                }
                _ => fail!(
                    "{}: invalid option -- '{}'\nusage: {} [-{}qv] [-n NUM | -c NUM | -NUM] [FILE]...",
                    name,
                    flag,
                    name,
                    if can_follow { "f" } else { "" }
                ),
            }
        }
    }
    if operands.is_empty() {
        operands.push("-");
    }
    Ok(Parsed {
        amount,
        headers: verbose || (operands.len() > 1 && !quiet),
        follow,
        operands,
    })
}

pub fn tail(args: &[&str]) -> Status {
    let parsed = parse_args(args, "tail", true)?;
    let out = match io::file(io::STDOUT) {
        Ok(file) => file,
        Err(err) => fail!("tail: stdout: {}", err),
    };
    match run(
        &parsed.operands,
        parsed.amount,
        parsed.headers,
        parsed.follow,
        &out,
    ) {
        Ok(status) => status,
        Err(FileSystemError::BrokenPipe) => Ok(()),
        Err(err) => fail!("tail: {}", err),
    }
}

fn run(
    operands: &[&str],
    amount: Amount,
    headers: bool,
    follow: bool,
    out: &File,
) -> fs::Result<Status> {
    let mut status = Ok(());
    let mut followed: Vec<(usize, Arc<File>)> = Vec::new();
    let mut shown = None;
    for (i, operand) in operands.iter().enumerate() {
        let file = match open_input(operand) {
            Ok(file) => file,
            Err(err) => {
                status = Err(io::report(format_args!(
                    "tail: cannot open '{}' for reading: {}",
                    operand, err
                )));
                continue;
            }
        };
        if headers {
            header(out, operands, i, &mut shown)?;
        }
        let mut window = Window::new(amount);
        let mut buf = [0u8; 512];
        let read = loop {
            match file.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => window.feed(&buf[..n], out)?,
                Err(err) => break Err(err),
            }
        };
        window.finish(out)?;
        match read {
            // A pipe never grows once it ends, so only files are followed.
            Ok(()) if *operand != "-" => followed.push((i, file)),
            Ok(()) => {}
            Err(err) => {
                status = Err(io::report(format_args!(
                    "tail: error reading '{}': {}",
                    operand, err
                )));
            }
        }
    }

    // Runs until Ctrl+C.
    while follow && !followed.is_empty() {
        task::sleep(FOLLOW_INTERVAL);
        let mut buf = [0u8; 512];
        for (i, file) in &followed {
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if headers {
                    header(out, operands, *i, &mut shown)?;
                }
                out.write_all(&buf[..n])?;
            }
        }
    }
    Ok(status)
}

pub(super) fn header(
    out: &File,
    operands: &[&str],
    i: usize,
    shown: &mut Option<usize>,
) -> fs::Result<()> {
    if *shown == Some(i) {
        return Ok(());
    }
    let name = if operands[i] == "-" {
        "standard input"
    } else {
        operands[i]
    };
    let gap = if shown.is_some() { "\n" } else { "" };
    *shown = Some(i);
    out.write_all(alloc::format!("{}==> {} <==\n", gap, name).as_bytes())
}

struct Window {
    amount: Amount,
    /// For `+N`: units still to skip.
    skip: u64,
    held: VecDeque<u8>,
    /// Newlines in `held`.
    newlines: u64,
}

impl Window {
    fn new(amount: Amount) -> Self {
        Self {
            amount,
            // `+N` counts from 1, and `+0` means the same as `+1`.
            skip: amount.count.saturating_sub(1),
            held: VecDeque::new(),
            newlines: 0,
        }
    }

    fn feed(&mut self, mut chunk: &[u8], out: &File) -> fs::Result<()> {
        let count = self.amount.count;
        match (self.amount.unit, self.amount.from_start) {
            (Unit::Bytes, true) => {
                let skipped = chunk
                    .len()
                    .min(usize::try_from(self.skip).unwrap_or(usize::MAX));
                self.skip -= skipped as u64;
                out.write_all(&chunk[skipped..])
            }
            (Unit::Lines, true) => {
                while self.skip > 0 {
                    let Some(end) = chunk.iter().position(|&b| b == b'\n') else {
                        return Ok(());
                    };
                    chunk = &chunk[end + 1..];
                    self.skip -= 1;
                }
                out.write_all(chunk)
            }
            (Unit::Bytes, false) => {
                self.held.extend(chunk);
                let limit = usize::try_from(count).unwrap_or(usize::MAX);
                let excess = self.held.len().saturating_sub(limit);
                self.held.drain(..excess);
                Ok(())
            }
            (Unit::Lines, false) if count == 0 => Ok(()),
            (Unit::Lines, false) => {
                self.held.extend(chunk);
                self.newlines += chunk.iter().filter(|&&b| b == b'\n').count() as u64;
                // Up to `count` whole lines, plus the line still being read.
                while self.newlines > count {
                    self.drop_line();
                }
                Ok(())
            }
        }
    }

    fn finish(&mut self, out: &File) -> fs::Result<()> {
        if let (Unit::Lines, false) = (self.amount.unit, self.amount.from_start) {
            // An unterminated last line counts as a line too.
            let partial = self.held.back().is_some_and(|&b| b != b'\n');
            if partial && self.newlines == self.amount.count {
                self.drop_line();
            }
        }
        let (front, back) = self.held.as_slices();
        out.write_all(front)?;
        out.write_all(back)?;
        self.held.clear();
        Ok(())
    }

    fn drop_line(&mut self) {
        match self.held.iter().position(|&b| b == b'\n') {
            Some(end) => {
                self.held.drain(..=end);
                self.newlines -= 1;
            }
            None => self.held.clear(),
        }
    }
}

fn parse_amount(value: &str, unit: Unit, name: &str) -> Result<Amount, Failed> {
    let (from_start, digits) = match value.strip_prefix('+') {
        Some(digits) => (true, digits),
        None => (false, value.strip_prefix('-').unwrap_or(value)),
    };
    let Ok(count) = digits.parse() else {
        let what = match unit {
            Unit::Lines => "lines",
            Unit::Bytes => "bytes",
        };
        fail!("{}: invalid number of {}: '{}'", name, what, value);
    };
    Ok(Amount {
        unit,
        count,
        from_start,
    })
}
