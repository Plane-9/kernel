use plane9_fs::FileSystemError;

use crate::{fs::{self, PathExt}, shell::{Shell, fail, io::{Io, Status}}};

pub fn cd(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    let target = match args {
        [] => shell.current_dir().join("/"),
        [dir] => shell.current_dir().join(dir),
        _ => fail!(io, "usage: cd [directory]"),
    };
    match fs::locate(&target) {
        Ok(located) if located.path.is_dir() => shell.set_current_dir(located.path),
        Ok(_) => fail!(io, "cd: {}: {}", target, FileSystemError::NotADirectory),
        Err(err) => fail!(io, "cd: {}: {}", target, err),
    }
    Ok(())
}
