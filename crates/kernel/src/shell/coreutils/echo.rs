use alloc::string::String;

use crate::shell::{
    fail,
    io::{self, STDOUT, Status},
};

/// Leading `-n`, `-e` and `-E` groups are options; anything else, even `-x`, is text.
/// One write, so control files get the whole line at once.
pub fn echo(args: &[&str]) -> Status {
    let mut newline = true;
    let mut escapes = false;
    let mut words = args;
    while let Some((first, rest)) = words.split_first() {
        let Some(group) = first.strip_prefix('-') else {
            break;
        };
        if group.is_empty() || !group.chars().all(|c| matches!(c, 'n' | 'e' | 'E')) {
            break;
        }
        for c in group.chars() {
            match c {
                'n' => newline = false,
                'e' => escapes = true,
                _ => escapes = false,
            }
        }
        words = rest;
    }

    let mut line = String::new();
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            line.push(' ');
        }
        if escapes {
            // `\c` stops all output, the newline included.
            if !unescape(word, &mut line) {
                newline = false;
                break;
            }
        } else {
            line.push_str(word);
        }
    }
    if newline {
        line.push('\n');
    }
    if let Err(err) = io::file(STDOUT).and_then(|file| file.write_all(line.as_bytes())) {
        fail!("echo: {}", err);
    }
    Ok(())
}

/// Appends `word` with its backslash escapes applied. False after `\c`.
fn unescape(word: &str, out: &mut String) -> bool {
    let mut chars = word.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(escaped) = chars.next() else {
            out.push('\\');
            break;
        };
        match escaped {
            '\\' => out.push('\\'),
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'c' => return false,
            'e' => out.push('\x1b'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            '0' | 'x' => {
                let (radix, max) = if escaped == '0' { (8, 3) } else { (16, 2) };
                let mut value = 0u32;
                let mut digits = 0;
                while digits < max
                    && let Some(d) = chars.peek().and_then(|c| c.to_digit(radix))
                {
                    value = value * radix + d;
                    digits += 1;
                    chars.next();
                }
                if escaped == 'x' && digits == 0 {
                    out.push_str("\\x");
                } else {
                    out.push(char::from_u32(value).unwrap_or('\u{fffd}'));
                }
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    true
}
