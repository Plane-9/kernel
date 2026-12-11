use crate::shell::{Shell, io::{Io, Status}};

pub fn exit(shell: &mut Shell, _io: &mut Io, _args: &[&str]) -> Status {
    shell.exit();
    Ok(())
}
