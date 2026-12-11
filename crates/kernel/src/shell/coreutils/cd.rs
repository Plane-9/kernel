use plane9_fs::FileSystemError;

use crate::{
    fs::{self, Path, PathExt},
    shell::{Shell, fail, io::Status},
    task,
};

pub fn cd(_shell: &mut Shell, args: &[&str]) -> Status {
    let target = match args {
        [] => Path::root(),
        [dir] => task::cwd().join(dir),
        _ => fail!("usage: cd [directory]"),
    };
    match fs::locate(&target) {
        Ok(located) if located.path.is_dir() => task::set_cwd(located.path),
        Ok(_) => fail!("cd: {}: {}", target, FileSystemError::NotADirectory),
        Err(err) => fail!("cd: {}: {}", target, err),
    }
    Ok(())
}
