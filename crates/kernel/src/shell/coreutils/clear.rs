use crate::{console, shell::io::Status};

pub fn clear(_args: &[&str]) -> Status {
    console::clear();
    Ok(())
}
