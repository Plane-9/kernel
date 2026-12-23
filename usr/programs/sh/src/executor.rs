use alloc::{format, string::String, vec, vec::Vec};
use plane9::{
    env, eprintln,
    error::Error,
    fs::{File, OpenOptions},
    note,
    path::{Component, PathBuf},
    println, sys,
};

use crate::{
    Shell, console_control, foreground,
    parser::{AndOr, Command, List, RedirectionWrite},
};

const PATH: &[&str] = &["/bin"];

fn text(path: &PathBuf) -> String {
    format!("{}", path.display())
}

fn move_fd(file: File, to: u64) {
    if file.fd == to {
        core::mem::forget(file); // already in place, so it must stay open
        return;
    }
    if sys::dup2(file.fd, to).is_err() {
        sys::exit(1);
    }
    let _ = file.close();
}

fn attach(file: File, to: u64) {
    move_fd(file, to);
}

impl Shell {
    pub fn execute(&mut self, list: &List) {
        for item in &list.nodes {
            if self.should_exit {
                break;
            }
            if !item.background {
                self.status = self.run_and_or(&item.node);
                continue;
            }
            match sys::fork_group() {
                Ok(0) => {
                    self.foreground = false;
                    let status = self.run_and_or(&item.node);
                    sys::exit(status);
                }
                Ok(pid) => {
                    println!("[{}]", pid);
                    self.status = 0;
                }
                Err(e) => {
                    eprintln!("sh: fork: {}", e);
                    self.status = 1;
                }
            }
        }
    }

    fn run_and_or(&mut self, node: &AndOr) -> i32 {
        let (lhs, rhs, run_on_success) = match node {
            AndOr::Pipeline(commands) => return self.run_pipeline(commands),
            AndOr::And { lhs, rhs } => (lhs, rhs, true),
            AndOr::Or { lhs, rhs } => (lhs, rhs, false),
        };
        self.status = self.run_and_or(lhs);
        if !self.should_exit && (self.status == 0) == run_on_success {
            self.run_and_or(rhs)
        } else {
            self.status
        }
    }

    fn run_pipeline(&mut self, commands: &[Command]) -> i32 {
        // These must change the shell itself, so no fork.
        if let [command] = commands {
            match command.args.first().map(String::as_str) {
                Some("cd") => return self.cd(&command.args[1..]),
                Some("exit") => return self.exit(&command.args[1..]),
                _ => {}
            }
        }

        let mut pids = Vec::new();
        let mut input = None; // read end of the previous pipe
        let mut failed = false;
        // The first stage leads a new group, which Ctrl+C interrupts while it runs.
        let mut group = None;

        for (i, command) in commands.iter().enumerate() {
            let pipe = if i + 1 < commands.len() {
                match sys::pipe() {
                    Ok(pipe) => Some(pipe),
                    Err(e) => {
                        eprintln!("sh: pipe: {}", e);
                        failed = true;
                        break;
                    }
                }
            } else {
                None
            };

            let forked = if self.foreground && group.is_none() {
                sys::fork_group()
            } else {
                sys::fork()
            };
            match forked {
                Ok(0) => {
                    let _ = note::reset();
                    if let Some(file) = input {
                        move_fd(file, 0);
                    }
                    if let Some((read, write)) = pipe {
                        let _ = read.close();
                        move_fd(write, 1);
                    }
                    self.run_child(command);
                }
                Ok(pid) => {
                    match group {
                        Some(group) => {
                            let _ = sys::set_group(pid, group);
                        }
                        None if self.foreground => group = Some(pid),
                        None => {}
                    }
                    pids.push(pid);
                }
                Err(e) => {
                    eprintln!("sh: fork: {}", e);
                    failed = true;
                }
            }

            // Drops the write end and the previous read end, closing both.
            input = pipe.map(|(read, _write)| read);
            if failed {
                break;
            }
        }
        drop(input);

        let previous = group.map(|group| {
            let previous = foreground();
            console_control(&format!("fg={}", group));
            previous
        });
        let mut status = 0;
        for pid in pids {
            status = loop {
                match sys::wait(pid) {
                    Err(Error::EINTR) => continue,
                    result => break result.unwrap_or(1),
                }
            };
        }
        if let Some(previous) = previous {
            console_control(&format!("fg={}", previous));
            // A job that died in another mode must not leave the shell in it.
            for mode in ["raw=off", "sig=on", "crnl=on", "echo=on"] {
                console_control(mode);
            }
        }
        if failed { 1 } else { status }
    }

    fn run_child(&self, command: &Command) -> ! {
        // Applied after the pipes, so `>` overrides `|`.
        if let Err(message) = self.redirect(command) {
            eprintln!("sh: {}", message);
            sys::exit(1);
        }

        let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
        let Some(&name) = args.first() else {
            sys::exit(0); // `> file` alone
        };
        match name {
            "cd" | "exit" => sys::exit(0),
            "pwd" => {
                println!("{}", self.cwd.display());
                sys::exit(0);
            }
            _ => {}
        }

        let candidates = if name.contains('/') {
            vec![self.resolve_path(name)]
        } else {
            PATH.iter()
                .map(|dir| PathBuf::from(*dir).join(name))
                .collect()
        };
        for path in candidates {
            match sys::exec(&text(&path), &args) {
                Err(e) if e == Error::ENOENT => {}
                Err(e) => {
                    eprintln!("sh: {}: {}", name, e);
                    sys::exit(126);
                }
                Ok(()) => {}
            }
        }
        eprintln!("sh: {}: command not found", name);
        sys::exit(127);
    }

    fn redirect(&self, command: &Command) -> Result<(), String> {
        if let Some(path) = &command.redir_in {
            let file = OpenOptions::new()
                .read(true)
                .open(&self.resolve_path(path))
                .map_err(|e| format!("{}: {:?}", path, e))?;
            attach(file, 0);
        }
        for (redir, fd) in [(&command.redir_out, 1), (&command.redir_err, 2)] {
            let (path, append) = match redir {
                Some(RedirectionWrite::Truncate(path)) => (path, false),
                Some(RedirectionWrite::Append(path)) => (path, true),
                None => continue,
            };
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(!append)
                .append(append)
                .open(&self.resolve_path(path))
                .map_err(|e| format!("{}: {:?}", path, e))?;
            attach(file, fd);
        }
        Ok(())
    }

    fn resolve_path(&self, path: &str) -> PathBuf {
        let path = PathBuf::from(path);
        let mut resolved = if path.is_absolute() {
            PathBuf::from("/")
        } else {
            self.cwd.clone()
        };
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::Normal(part) => {
                    resolved.push(part);
                }
                _ => {}
            }
        }
        resolved
    }

    fn cd(&mut self, args: &[String]) -> i32 {
        let target = match args {
            [] => PathBuf::from("/"),
            [dir] if dir == "-" => self.previous_cwd.clone(),
            [dir] => self.resolve_path(dir),
            _ => {
                eprintln!("sh: cd: too many arguments");
                return 1;
            }
        };
        if let Err(e) = env::set_current_dir(&text(&target)) {
            eprintln!("sh: cd: {}: {}", target.display(), e);
            return 1;
        }
        self.previous_cwd = core::mem::replace(&mut self.cwd, env::current_dir());
        0
    }

    fn exit(&mut self, args: &[String]) -> i32 {
        self.should_exit = true;
        args.first()
            .and_then(|a| a.parse().ok())
            .unwrap_or(self.status)
    }
}
