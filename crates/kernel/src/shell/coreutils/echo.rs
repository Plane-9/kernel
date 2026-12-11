use crate::shell::{Shell, io::{Io, Status}};
use core::fmt::Write;

pub fn echo(_shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    writeln!(io.stdout, "{}", args.join(" "))?;
    Ok(())
}
