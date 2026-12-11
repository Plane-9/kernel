use crate::{fs::{self, PathExt}, shell::{Shell, coreutils::helper::for_each_path, io::{Io, Status}}};

pub fn touch(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    for_each_path(shell, io, args, "touch", |path| {
        if path.exists() {
            Ok(())
        } else {
            fs::create_file(path).map(|_| ())
        }
    })
}
