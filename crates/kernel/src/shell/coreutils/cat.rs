use crate::{fs::File, shell::{Shell, fail, io::{self, Io, Status}}};

/// With no files, copies stdin to stdout until end of file (Ctrl+D on the console).
pub fn cat(shell: &mut Shell, io: &mut Io, args: &[&str]) -> Status {
    if args.is_empty() {
        return match io::copy(&mut io.stdin, &mut io.stdout) {
            Ok(_) => Ok(()),
            Err(err) => fail!(io, "cat: {}", err),
        };
    }

    let mut status = Ok(());
    for arg in args {
        let path = shell.current_dir().join(arg);
        let copied = File::open(&path).and_then(|mut file| io::copy(&mut file, &mut io.stdout));
        if let Err(err) = copied {
            status = Err(io.report(format_args!("cat: {}: {}", path, err)));
        }
    }
    status
}


