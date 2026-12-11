use crate::{
    fs::{self, FileSystemError},
    shell::{
        coreutils::helper::parse_flags,
        fail,
        io::{self, Status},
    },
    task,
};

/// `ln -s TARGET [LINK]` or `ln -s TARGET... DIRECTORY`.
pub fn ln(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "ln", "sfn")?;
    if !flags.has('s') {
        fail!("ln: hard links are not supported, use ln -s");
    }
    let cwd = task::cwd();
    let (targets, dest) = match operands.as_slice() {
        [] => fail!("ln: missing file operand"),
        [target] => (&operands[..1], cwd.join(base_name(target))),
        [targets @ .., last] => (targets, cwd.join(last)),
    };
    // A directory destination receives each link under its target's name; `-n` does not
    // follow a symlink to one.
    let dest_is_dir = if flags.has('n') {
        fs::stat_no_follow(&dest).is_ok_and(|meta| meta.is_dir() || meta.is_attachment())
    } else {
        fs::is_dir(&dest)
    };
    let into_dir = operands.len() > 2 || (operands.len() == 2 && dest_is_dir);
    if operands.len() > 2 && !dest_is_dir {
        fail!("ln: target '{}': {}", dest, FileSystemError::NotADirectory);
    }

    let mut status = Ok(());
    for target in targets {
        let link = if into_dir {
            dest.join(base_name(target))
        } else {
            dest.clone()
        };
        if flags.has('f') && fs::stat_no_follow(&link).is_ok_and(|meta| !meta.is_dir()) {
            let _ = fs::remove(&link);
        }
        if let Err(err) = fs::create_symlink(&link, target) {
            status = Err(io::report(format_args!(
                "ln: failed to create symbolic link '{}': {}",
                link, err
            )));
        }
    }
    status
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}
