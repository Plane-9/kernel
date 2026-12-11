use crate::shell::{Shell, io::Status};

pub fn exit(shell: &mut Shell, _args: &[&str]) -> Status {
    shell.exit();
    Ok(())
}
