//! The `#!` line of scripts.

use alloc::vec::Vec;

/// The longest `#!` line, without its newline.
const MAX_LINE: usize = 255;

/// The program that runs a script, as its first line names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Script<'a> {
    pub interpreter: &'a str,
    /// The rest of the line, which is a single argument even if it has spaces.
    pub argument: Option<&'a str>,
}

impl<'a> Script<'a> {
    /// Parses the first line of `image`. Returns `None` if it is not a valid `#!` line.
    pub fn parse(image: &'a [u8]) -> Option<Self> {
        let rest = image.strip_prefix(b"#!")?;
        let end = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .unwrap_or(rest.len());
        // Arguments end in NUL, so the line cannot have one.
        if end + 2 > MAX_LINE || rest[..end].contains(&0) {
            return None;
        }
        let line = core::str::from_utf8(&rest[..end]).ok()?;
        let line = line.trim_matches([' ', '\t']);
        let (interpreter, argument) = match line.split_once([' ', '\t']) {
            Some((interpreter, argument)) => {
                (interpreter, Some(argument.trim_start_matches([' ', '\t'])))
            }
            None => (line, None),
        };
        (!interpreter.is_empty()).then_some(Self {
            interpreter,
            argument,
        })
    }

    /// Returns the arguments of the interpreter: its own, then `path` in place of the first
    /// of `args`, then the others. Each ends in NUL.
    pub fn args(&self, path: &str, args: &[u8]) -> Vec<u8> {
        let mut all = Vec::new();
        for arg in [Some(self.interpreter), self.argument, Some(path)]
            .into_iter()
            .flatten()
        {
            all.extend_from_slice(arg.as_bytes());
            all.push(0);
        }
        for arg in args.split_inclusive(|&byte| byte == 0).skip(1) {
            all.extend_from_slice(arg);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn parse(image: &[u8]) -> Option<(&str, Option<&str>)> {
        Script::parse(image).map(|script| (script.interpreter, script.argument))
    }

    #[test]
    fn parses_the_interpreter_and_one_argument() {
        assert_eq!(parse(b"#!/bin/sh\necho hi\n"), Some(("/bin/sh", None)));
        assert_eq!(parse(b"#!/bin/sh"), Some(("/bin/sh", None)));
        assert_eq!(
            parse(b"#! \t/bin/sh \t-e -x \t\n"),
            Some(("/bin/sh", Some("-e -x")))
        );
    }

    #[test]
    fn rejects_what_is_not_a_script() {
        assert_eq!(parse(b""), None);
        assert_eq!(parse(b"#"), None);
        assert_eq!(parse(b"\x7fELF"), None);
        assert_eq!(parse(b"echo hi\n"), None);
        assert_eq!(parse(b"#!\n/bin/sh\n"), None);
        assert_eq!(parse(b"#!  \t\n"), None);
        assert_eq!(parse(b"#!/bin/sh\0-c\n"), None);
        assert_eq!(parse(b"#!/bin/\xff\n"), None);
    }

    #[test]
    fn limits_the_length_of_the_line() {
        let mut image = vec![b'a'; MAX_LINE];
        image[..2].copy_from_slice(b"#!");
        assert!(parse(&image).is_some());
        image.push(b'a');
        assert_eq!(parse(&image), None);
    }

    #[test]
    fn puts_the_script_before_its_arguments() {
        let script = Script::parse(b"#!/bin/sh -e\n").unwrap();
        assert_eq!(
            script.args("./run", b"run\0one\0\0"),
            b"/bin/sh\0-e\0./run\0one\0\0"
        );
        let script = Script::parse(b"#!/bin/sh\n").unwrap();
        assert_eq!(script.args("run", b""), b"/bin/sh\0run\0");
    }
}
