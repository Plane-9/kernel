use crate::{fs, shell::{Shell, fail, io::{Io, Status}}};

pub fn for_each_path(
    shell: &mut Shell,
    io: &mut Io,
    args: &[&str],
    name: &str,
    action: impl Fn(&fs::Path) -> fs::Result<()>,
) -> Status {
    if args.is_empty() {
        fail!(io, "usage: {} <path>...", name);
    }
    let mut status = Ok(());
    for arg in args {
        let path = shell.current_dir().join(arg);
        if let Err(err) = action(&path) {
            status = Err(io.report(format_args!("{}: {}: {}", name, path, err)));
        }
    }
    status
}
