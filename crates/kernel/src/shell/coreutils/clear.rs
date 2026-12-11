use crate::{console, shell::{Shell, io::{Io, Status}}};

pub fn clear(_shell: &mut Shell, _io: &mut Io, _args: &[&str]) -> Status {
    console::clear();
    Ok(())
}
