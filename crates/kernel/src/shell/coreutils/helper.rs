use alloc::{string::String, sync::Arc, vec::Vec};

use crate::{
    fs::{self, File},
    shell::{
        fail,
        io::{self, Failed, Status},
    },
    task,
};

/// The short flags given to a command.
pub struct Flags(String);

impl Flags {
    pub fn has(&self, flag: char) -> bool {
        self.0.contains(flag)
    }

    pub fn last_of(&self, flags: &str) -> Option<char> {
        self.0.chars().rev().find(|flag| flags.contains(*flag))
    }
}

/// Splits short flags, which can be grouped (`-la`) and mixed with operands, from operands.
pub fn parse_flags<'a>(
    args: &[&'a str],
    name: &str,
    known: &str,
) -> Result<(Flags, Vec<&'a str>), Failed> {
    let mut flags = String::new();
    let mut operands = Vec::new();
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        if arg == "--" {
            operands.extend(rest.by_ref().copied());
            break;
        }
        if arg.starts_with("--") {
            fail!("{}: unrecognized option '{}'", name, arg);
        }
        match arg.strip_prefix('-') {
            Some(group) if !group.is_empty() => {
                for flag in group.chars() {
                    if !known.contains(flag) {
                        fail!("{}: invalid option -- '{}'", name, flag);
                    }
                    flags.push(flag);
                }
            }
            _ => operands.push(arg),
        }
    }
    Ok((Flags(flags), operands))
}

pub fn for_each_operand(
    operands: &[&str],
    name: &str,
    what: &str,
    mut action: impl FnMut(&fs::Path) -> fs::Result<()>,
) -> Status {
    if operands.is_empty() {
        fail!("{}: missing operand", name);
    }
    let cwd = task::cwd();
    let mut status = Ok(());
    for operand in operands {
        if let Err(err) = action(&cwd.join(operand)) {
            status = Err(io::report(format_args!(
                "{}: {} '{}': {}",
                name, what, operand, err
            )));
        }
    }
    status
}

/// The file to read for an operand: stdin for `-`.
pub fn open_input(operand: &str) -> fs::Result<Arc<File>> {
    if operand == "-" {
        return io::file(io::STDIN);
    }
    let path = task::cwd().join(operand);
    if fs::is_dir(&path) {
        return Err(fs::FileSystemError::IsADirectory);
    }
    File::open(&path).map(Arc::new)
}
