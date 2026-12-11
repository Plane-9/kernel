use crate::{
    fs::File,
    shell::{
        fail,
        io::{self, Status},
    },
    task,
};

/// With no files, copies stdin to stdout until end of file (Ctrl+D on the console).
pub fn cat(args: &[&str]) -> Status {
    let stdout = match io::file(io::STDOUT) {
        Ok(file) => file,
        Err(err) => fail!("cat: stdout: {}", err),
    };
    if args.is_empty() {
        let copied = io::file(io::STDIN).and_then(|stdin| io::copy(&stdin, &stdout));
        return match copied {
            Ok(_) => Ok(()),
            Err(err) => fail!("cat: {}", err),
        };
    }

    let mut status = Ok(());
    for arg in args {
        let path = task::cwd().join(arg);
        let copied = File::open(&path).and_then(|file| io::copy(&file, &stdout));
        if let Err(err) = copied {
            status = Err(io::report(format_args!("cat: {}: {}", path, err)));
        }
    }
    status
}
