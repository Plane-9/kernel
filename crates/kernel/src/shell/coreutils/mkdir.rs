use crate::{
    fs::{self, FileSystemError, Path, PathExt},
    shell::{
        coreutils::helper::{for_each_operand, parse_flags},
        io::Status,
    },
};

pub fn mkdir(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "mkdir", "p")?;
    if flags.has('p') {
        for_each_operand(&operands, "mkdir", "cannot create directory", create_all)
    } else {
        for_each_operand(&operands, "mkdir", "cannot create directory", |path| {
            fs::create_dir(path).map(|_| ())
        })
    }
}

/// `-p`: creates missing parents, and is fine with directories that exist.
fn create_all(path: &Path) -> fs::Result<()> {
    let mut current = Path::root();
    for component in path.components() {
        current = current.join(component);
        if !current.exists() {
            fs::create_dir(&current)?;
        } else if !current.is_dir() {
            return Err(FileSystemError::NotADirectory);
        }
    }
    Ok(())
}
