use crate::{
    fs,
    shell::{coreutils::helper::for_each_path, io::Status},
};

pub fn rm(args: &[&str]) -> Status {
    for_each_path(args, "rm", fs::remove)
}
