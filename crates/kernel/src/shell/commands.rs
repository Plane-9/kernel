// SPDX-License-Identifier: MPL-2.0

use core::fmt::Write;

use super::{
    Shell,
    io::{self, Io, Status, fail},
};
use crate::{
    colored, console,
    fs::{self, File, FileSystemError, NodeKind, PathExt},
};

pub type Command = fn(&mut Shell, &mut Io, &[&str]) -> Status;

const COMMANDS: &[(&str, Command)] = &[
    ("cat", cat),
    ("cd", cd),
    ("clear", clear),
    ("echo", echo),
    ("exit", exit),
    ("help", help),
    ("ls", ls),
    ("mkdir", mkdir),
    ("pwd", pwd),
    ("rm", rm),
    ("touch", touch),
];

pub fn find(name: &str) -> Option<Command> {
    COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|&(_, command)| command)
}

fn exit(shell: &mut Shell, _io: &mut Io, _args: &[&str]) -> Status {
    shell.exit();
    Ok(())
}

fn help(_shell: &mut Shell, io: &mut Io, _args: &[&str]) -> Status {
    writeln!(
        io.stdout,
        "This is plane9, a file oriented operating system."
    )?;
    write!(io.stdout, "Commands:")?;
    for (name, _) in COMMANDS {
        write!(io.stdout, " {name}")?;
    }
    writeln!(io.stdout)?;
    Ok(())
}

fn clear(_shell: &mut Shell, _io: &mut Io, _args: &[&str]) -> Status {
    console::clear();
    Ok(())
}

fn pwd(shell: &mut Shell, io: &mut Io, _args: &[&str]) -> Status {
    writeln!(io.stdout, "{}", shell.current_dir())?;
    Ok(())
}

fn echo(_shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    writeln!(io.stdout, "{}", args.join(" "))?;
    Ok(())
}

fn cd(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    let target = match args {
        [] => shell.current_dir().join("/"),
        [dir] => shell.current_dir().join(dir),
        _ => fail!(io, "usage: cd [directory]"),
    };
    match fs::locate(&target) {
        Ok(located) if located.path.is_dir() => shell.set_current_dir(located.path),
        Ok(_) => fail!(io, "cd: {}: {}", target, FileSystemError::NotADirectory),
        Err(err) => fail!(io, "cd: {}: {}", target, err),
    }
    Ok(())
}

fn ls(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    let path = match args {
        [] => shell.current_dir().clone(),
        [dir] => shell.current_dir().join(dir),
        _ => fail!(io, "usage: ls [directory]"),
    };
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(err) => fail!(io, "ls: {}: {}", path, err),
    };

    // Files get one name per line, so other programs can read them.
    if !io::is_terminal(&io.stdout) {
        for entry in &entries {
            writeln!(io.stdout, "{}", entry.name)?;
        }
        return Ok(());
    }
    for entry in &entries {
        match entry.kind {
            NodeKind::Directory | NodeKind::Attachment => {
                write!(io.stdout, "{}  ", colored!(34, entry.name))?
            }
            _ => write!(io.stdout, "{}  ", entry.name)?,
        }
    }
    if !entries.is_empty() {
        writeln!(io.stdout)?;
    }
    Ok(())
}

/// With no files, copies stdin to stdout until end of file (Ctrl+D on the console).
fn cat(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    if args.is_empty() {
        return match io::copy(&mut io.stdin, &mut io.stdout) {
            Ok(_) => Ok(()),
            Err(err) => fail!(io, "cat: {}", err),
        };
    }

    let mut status = Ok(());
    for arg in args {
        let path = shell.current_dir().join(arg);
        let copied = File::open(&path).and_then(|mut file| io::copy(&mut file, &mut io.stdout));
        if let Err(err) = copied {
            status = Err(io.report(format_args!("cat: {}: {}", path, err)));
        }
    }
    status
}

fn mkdir(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    for_each_path(shell, io, args, "mkdir", |path| {
        fs::create_dir(path).map(|_| ())
    })
}

fn touch(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    for_each_path(shell, io, args, "touch", |path| {
        if path.exists() {
            Ok(())
        } else {
            fs::create_file(path).map(|_| ())
        }
    })
}

fn rm(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    for_each_path(shell, io, args, "rm", fs::remove)
}

/// Runs `action` on every argument, reporting each failure and carrying on.
fn for_each_path(
    shell: &mut Shell,
    io: &mut Io,
    args: &[&str],
    name: &str,
    action: impl Fn(&fs::Path) -> fs::Result<()>,
) -> Status {
    if args.is_empty() {
        fail!(io, "usage: {} <path>...", name);
    }
    let mut status = Ok(());
    for arg in args {
        let path = shell.current_dir().join(arg);
        if let Err(err) = action(&path) {
            status = Err(io.report(format_args!("{}: {}: {}", name, path, err)));
        }
    }
    status
}
