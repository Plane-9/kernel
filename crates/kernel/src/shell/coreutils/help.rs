use core::fmt::Write;

use crate::shell::{
    commands::COMMANDS,
    io::{Status, stdout},
};

pub fn help(_args: &[&str]) -> Status {
    let mut out = stdout();
    writeln!(out, "This is plane9, a file oriented operating system.")?;
    write!(out, "Commands:")?;
    for (name, _) in COMMANDS {
        write!(out, "\n{name}")?;
    }
    writeln!(out)?;
    Ok(())
}
