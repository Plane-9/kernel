use crate::{
    fs, shell::{
        Shell, coreutils::helper::for_each_path, io::{Io, Status}
    }
};

pub fn rm(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    for_each_path(shell, io, args, "rm", fs::remove)
}
