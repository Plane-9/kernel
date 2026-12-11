use core::fmt::Write;

use plane9_fs::FileSystemError;

use crate::{
    fs::{self, Path, PathExt},
    shell::{
        Shell, fail,
        io::{Status, stdout},
    },
    task,
};

/// `cd -` goes back to the previous directory and prints it.
pub fn cd(shell: &mut Shell, args: &[&str]) -> Status {
    let target = match args {
        [] | ["~"] => Path::root(),
        ["-"] => match &shell.previous_dir {
            Some(previous) => previous.clone(),
            None => fail!("cd: OLDPWD not set"),
        },
        [dir] => task::cwd().join(dir),
        _ => fail!("cd: too many arguments"),
    };
    match fs::locate(&target) {
        Ok(located) if located.path.is_dir() => {
            shell.previous_dir = Some(task::cwd());
            task::set_cwd(located.path);
        }
        Ok(_) => fail!("cd: {}: {}", target, FileSystemError::NotADirectory),
        Err(err) => fail!("cd: {}: {}", target, err),
    }
    if args == ["-"] {
        writeln!(stdout(), "{}", task::cwd())?;
    }
    Ok(())
}
