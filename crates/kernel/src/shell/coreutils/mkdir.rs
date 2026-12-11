use crate::{fs, shell::{Shell, coreutils::helper::for_each_path, io::{Io, Status}}};

pub fn mkdir(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    for_each_path(shell, io, args, "mkdir", |path| {
        fs::create_dir(path).map(|_| ())
    })
}
