use alloc::format;

use crate::shell::{
    fail,
    io::{self, STDOUT, Status},
};

/// One write, so control files get the whole line at once.
pub fn echo(args: &[&str]) -> Status {
    let line = format!("{}\n", args.join(" "));
    if let Err(err) = io::file(STDOUT).and_then(|file| file.write_all(line.as_bytes())) {
        fail!("echo: {}", err);
    }
    Ok(())
}
