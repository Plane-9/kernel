use crate::{
    fs::{self, PathExt},
    shell::{coreutils::helper::for_each_path, io::Status},
};

pub fn touch(args: &[&str]) -> Status {
    for_each_path(args, "touch", |path| {
        if path.exists() {
            Ok(())
        } else {
            fs::create_file(path).map(|_| ())
        }
    })
}
