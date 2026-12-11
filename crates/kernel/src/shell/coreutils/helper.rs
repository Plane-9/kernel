use crate::{
    fs,
    shell::{
        fail,
        io::{self, Status},
    },
    task,
};

/// Runs `action` on each argument, resolved from the current directory.
pub fn for_each_path(
    args: &[&str],
    name: &str,
    action: impl Fn(&fs::Path) -> fs::Result<()>,
) -> Status {
    if args.is_empty() {
        fail!("usage: {} <path>...", name);
    }
    let cwd = task::cwd();
    let mut status = Ok(());
    for arg in args {
        let path = cwd.join(arg);
        if let Err(err) = action(&path) {
            status = Err(io::report(format_args!("{}: {}: {}", name, path, err)));
        }
    }
    status
}
