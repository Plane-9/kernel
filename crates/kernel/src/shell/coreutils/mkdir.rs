use crate::{
    fs,
    shell::{coreutils::helper::for_each_path, io::Status},
};

pub fn mkdir(args: &[&str]) -> Status {
    for_each_path(args, "mkdir", |path| fs::create_dir(path).map(|_| ()))
}
