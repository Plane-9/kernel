use core::fmt::Write;

use crate::{
    shell::io::{Status, stdout},
    task,
};

pub fn pwd(_args: &[&str]) -> Status {
    writeln!(stdout(), "{}", task::cwd())?;
    Ok(())
}
