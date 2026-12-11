use crate::shell::{Shell, io::{Io, Status}};
use core::fmt::Write;
// FIX: erro bizarro

pub fn pwd(shell: &mut Shell, io: &mut Io, _args: &[&str]) -> Status {
    writeln!(io.stdout, "{}", shell.current_dir())?;
    Ok(())
}
