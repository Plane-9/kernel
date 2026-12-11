use crate::shell::{Shell, commands::COMMANDS, io::{Io, Status}};
use core::fmt::Write;

pub fn help(_shell: &mut Shell, io: &mut Io, _args: &[&str]) -> Status {
    writeln!(
        io.stdout,
        "This is plane9, a file oriented operating system."
    )?;
    write!(io.stdout, "Commands:")?;
    for (name, _) in COMMANDS {
        write!(io.stdout, "\n{name}")?;
    }
    writeln!(io.stdout)?;
    Ok(())
}
