use alloc::{string::String, vec::Vec};
use core::fmt::Write;

use crate::{
    fs::{self, File},
    shell::{
        coreutils::helper::{open_input, parse_flags},
        fail,
        io::{self, Failed, Out, Status, stdout},
        regex::{self, Regex, Syntax},
    },
};

const MATCH_COLOR: &str = "1;31";
const FILE_COLOR: u8 = 35;
const LINE_COLOR: u8 = 32;
const SEP_COLOR: u8 = 36;

struct Options {
    invert: bool,
    line_numbers: bool,
    count: bool,
    files_with_matches: bool,
    quiet: bool,
    only_matching: bool,
    words: bool,
    whole_line: bool,
    with_filename: bool,
    color: bool,
}

pub fn grep(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "grep", "ivnclqowxHhsFEG")?;
    let Some((pattern, paths)) = operands.split_first() else {
        fail!("usage: grep [-ivnclqowxHhsFEG] PATTERN [FILE]...");
    };
    let syntax = match flags.last_of("FEG") {
        Some('F') => Syntax::Fixed,
        Some('E') => Syntax::Extended,
        _ => Syntax::Basic,
    };
    let regex = match Regex::new(pattern, syntax, flags.has('i')) {
        Ok(regex) => regex,
        Err(err) => fail!("grep: {}", err),
    };
    let paths: &[&str] = if paths.is_empty() { &["-"] } else { paths };
    let opts = Options {
        invert: flags.has('v'),
        line_numbers: flags.has('n'),
        count: flags.has('c'),
        files_with_matches: flags.has('l'),
        quiet: flags.has('q'),
        only_matching: flags.has('o'),
        words: flags.has('w'),
        whole_line: flags.has('x'),
        with_filename: match flags.last_of("Hh") {
            Some('H') => true,
            Some(_) => false,
            None => paths.len() > 1,
        },
        color: io::is_terminal(io::STDOUT),
    };
    let silent = flags.has('s');

    let mut out = stdout();
    let mut selected = false;
    let mut error = false;
    for path in paths {
        let name = if *path == "-" {
            "(standard input)"
        } else {
            path
        };
        let file = match open_input(path) {
            Ok(file) => file,
            Err(err) => {
                if !silent {
                    io::report(format_args!("grep: {}: {}", path, err));
                }
                error = true;
                continue;
            }
        };
        match search(&file, name, &regex, &opts, &mut out) {
            Ok(found) => selected |= found,
            Err(err) => {
                if !silent {
                    io::report(format_args!("grep: {}: {}", path, err));
                }
                error = true;
            }
        }
        if selected && opts.quiet {
            return Ok(());
        }
    }
    if error || !selected {
        return Err(Failed);
    }
    Ok(())
}

fn search(
    file: &File,
    name: &str,
    regex: &Regex,
    opts: &Options,
    out: &mut Out,
) -> fs::Result<bool> {
    let mut count = 0u64;
    let mut number = 0u64;
    while let Some(line) = io::read_line(file)? {
        number += 1;
        let chars: Vec<char> = line.chars().collect();
        let matched = find(regex, &chars, 0, opts).is_some();
        if matched == opts.invert {
            continue;
        }
        count += 1;
        if opts.quiet {
            return Ok(true);
        }
        if opts.files_with_matches {
            break;
        }
        if opts.count {
            continue;
        }
        if print_line(out, name, number, &chars, regex, opts).is_err() {
            return Ok(true);
        }
    }

    if opts.files_with_matches && count > 0 {
        let _ = write_colored(out, name, FILE_COLOR, opts).and_then(|_| writeln!(out));
    } else if opts.count {
        let _ = write_prefix(out, name, None, opts).and_then(|_| writeln!(out, "{}", count));
    }
    Ok(count > 0)
}

/// The next match at or after `from`, honoring `-w` and `-x`.
fn find(regex: &Regex, chars: &[char], from: usize, opts: &Options) -> Option<(usize, usize)> {
    regex.find(chars, from, |start, end| {
        if opts.whole_line {
            return start == 0 && end == chars.len();
        }
        if opts.words {
            let before = start.checked_sub(1).map(|i| chars[i]);
            let after = chars.get(end).copied();
            return start != end
                && !before.is_some_and(regex::is_word)
                && !after.is_some_and(regex::is_word);
        }
        true
    })
}

fn print_line(
    out: &mut Out,
    name: &str,
    number: u64,
    chars: &[char],
    regex: &Regex,
    opts: &Options,
) -> core::fmt::Result {
    // `-v` lines have no matches to show or color.
    let highlight = !opts.invert && (opts.only_matching || opts.color);
    if !highlight {
        write_prefix(out, name, Some(number), opts)?;
        let line: String = chars.iter().collect();
        return writeln!(out, "{}", line);
    }

    let mut written = 0;
    let mut from = 0;
    if !opts.only_matching {
        write_prefix(out, name, Some(number), opts)?;
    }
    while from <= chars.len() {
        let Some((start, end)) = find(regex, chars, from, opts) else {
            break;
        };
        if start == end {
            from = end + 1;
            continue;
        }
        let matched: String = chars[start..end].iter().collect();
        if opts.only_matching {
            write_prefix(out, name, Some(number), opts)?;
            write_match(out, &matched, opts)?;
            writeln!(out)?;
        } else {
            let before: String = chars[written..start].iter().collect();
            out.write_str(&before)?;
            write_match(out, &matched, opts)?;
        }
        written = end;
        from = end;
    }
    if !opts.only_matching {
        let rest: String = chars[written..].iter().collect();
        writeln!(out, "{}", rest)?;
    }
    Ok(())
}

fn write_prefix(
    out: &mut Out,
    name: &str,
    number: Option<u64>,
    opts: &Options,
) -> core::fmt::Result {
    if opts.with_filename {
        write_colored(out, name, FILE_COLOR, opts)?;
        write_colored(out, ":", SEP_COLOR, opts)?;
    }
    if let Some(number) = number
        && opts.line_numbers
    {
        write_colored(out, number, LINE_COLOR, opts)?;
        write_colored(out, ":", SEP_COLOR, opts)?;
    }
    Ok(())
}

fn write_match(out: &mut Out, text: &str, opts: &Options) -> core::fmt::Result {
    if opts.color {
        write!(out, "\x1b[{}m{}\x1b[0m", MATCH_COLOR, text)
    } else {
        out.write_str(text)
    }
}

fn write_colored(
    out: &mut Out,
    text: impl core::fmt::Display,
    code: u8,
    opts: &Options,
) -> core::fmt::Result {
    if opts.color {
        write!(out, "\x1b[{}m{}\x1b[0m", code, text)
    } else {
        write!(out, "{}", text)
    }
}
