use crate::{
    fs::{self, PathExt},
    shell::{
        coreutils::helper::{for_each_operand, parse_flags},
        io::Status,
    },
};

pub fn touch(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "touch", "c")?;
    for_each_operand(&operands, "touch", "cannot touch", |path| {
        if path.exists() || flags.has('c') {
            Ok(())
        } else {
            fs::create_file(path).map(|_| ())
        }
    })
}
