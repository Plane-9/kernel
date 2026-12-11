use crate::{
    fs::{self, FileSystemError, NodeData, Path},
    shell::{
        coreutils::helper::{for_each_operand, parse_flags},
        fail,
        io::Status,
    },
    task,
};

pub fn rm(args: &[&str]) -> Status {
    let (flags, operands) = parse_flags(args, "rm", "rRfd")?;
    let recursive = flags.has('r') || flags.has('R');
    let force = flags.has('f');
    if operands.is_empty() {
        return if force {
            Ok(())
        } else {
            fail!("rm: missing operand")
        };
    }
    for operand in &operands {
        let last = operand.trim_end_matches('/').rsplit('/').next();
        if matches!(last, Some(".") | Some("..")) {
            fail!(
                "rm: refusing to remove '.' or '..' directory: skipping '{}'",
                operand
            );
        }
        if recursive && task::cwd().join(operand).is_root() {
            fail!("rm: it is dangerous to operate recursively on '/'");
        }
    }

    for_each_operand(&operands, "rm", "cannot remove", |path| {
        let meta = match fs::stat_no_follow(path) {
            Ok(meta) => meta,
            Err(FileSystemError::NotFound) if force => return Ok(()),
            Err(err) => return Err(err),
        };
        match meta.kind {
            NodeData::Directory if recursive => remove_tree(path),
            NodeData::Directory if !flags.has('d') => Err(FileSystemError::IsADirectory),
            _ => fs::remove(path),
        }
    })
}

/// Removes a directory and everything under it. Symlinks and attachments are removed
/// themselves, never entered.
fn remove_tree(path: &Path) -> fs::Result<()> {
    for entry in fs::read_dir(path)? {
        let child = path.join(&entry.name);
        match fs::stat_no_follow(&child)?.kind {
            NodeData::Directory => remove_tree(&child)?,
            _ => fs::remove(&child)?,
        }
    }
    fs::remove(path)
}
