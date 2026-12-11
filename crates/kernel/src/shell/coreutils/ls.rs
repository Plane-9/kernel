use plane9_fs::NodeKind;

use crate::{colored, fs, shell::{Shell, fail, io::{self, Io, Status}}};
use core::fmt::Write;


pub fn ls(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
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


