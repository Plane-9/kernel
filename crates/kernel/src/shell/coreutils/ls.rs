use core::fmt::Write;

use plane9_fs::NodeKind;

use crate::{
    colored, fs,
    shell::{
        fail,
        io::{self, Status, stdout},
    },
    task,
};

pub fn ls(args: &[&str]) -> Status {
    let path = match args {
        [] => task::cwd(),
        [dir] => task::cwd().join(dir),
        _ => fail!("usage: ls [directory]"),
    };
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(err) => fail!("ls: {}: {}", path, err),
    };

    let mut out = stdout();
    // Files and pipes get one name per line, so other programs can read them.
    if !io::is_terminal(io::STDOUT) {
        for entry in &entries {
            writeln!(out, "{}", entry.name)?;
        }
        return Ok(());
    }
    for entry in &entries {
        match entry.kind {
            NodeKind::Directory | NodeKind::Attachment => {
                write!(out, "{}  ", colored!(34, entry.name))?
            }
            _ => write!(out, "{}  ", entry.name)?,
        }
    }
    if !entries.is_empty() {
        writeln!(out)?;
    }
    Ok(())
}
