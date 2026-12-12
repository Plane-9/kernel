// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, sync::Arc, vec::Vec};
use core::fmt::Write;

use crate::{
    colored,
    fs::{File, Result},
    input,
    task::{self, FdTable},
};

mod commands;
mod coreutils;
mod io;
mod parse;
mod regex;

use commands::{Builtin, Kind};
use io::{Failed, Status, fail, stdout};
use parse::{Command, Redirect};

pub struct Shell {
    should_exit: bool,
    stdin: Arc<File>,
    user: &'static str, //TODO: add correst structs
    host: &'static str,
    privilege: char,
    previous_dir: Option<crate::fs::Path>,
    /// The last pipeline was stopped by Ctrl+C.
    interrupted: bool,
    jobs: Vec<Job>,
}

/// A pipeline started with `&`.
struct Job {
    number: usize,
    ids: Vec<u64>,
    temps: Vec<crate::fs::Path>,
    text: String,
}

impl Shell {
    pub fn new() -> Result<Self> {
        Ok(Self {
            should_exit: false,
            stdin: io::file(io::STDIN)?,
            user: "root",
            host: "plane9VM",
            privilege: '#',
            previous_dir: None,
            interrupted: false,
            jobs: Vec::new(),
        })
    }

    pub fn run(&mut self) {
        while !self.should_exit {
            self.reap_jobs();
            let prompt = alloc::format!(
                "[{}@{}:{}]{} ",
                self.user,
                self.host,
                task::cwd(),
                self.privilege
            );
            let _ = write!(stdout(), "{}", colored!(32, prompt));

            let line = io::read_line(&self.stdin);
            match line {
                Ok(Some(line)) => self.exec_line(&line),
                Ok(None) => {
                    let _ = writeln!(stdout()); // Ctrl+D at the prompt
                }
                Err(err) => {
                    io::report(format_args!("sh: stdin: {}", err));
                }
            }
        }
    }

    pub fn exit(&mut self) {
        self.should_exit = true;
    }

    fn exec_line(&mut self, line: &str) {
        let mut steps = match parse::parse(line) {
            Ok(steps) => steps,
            Err(err) => {
                io::report(format_args!("sh: {}", err));
                return;
            }
        };
        // Like other shells, read every here-document before running anything.
        for step in &mut steps {
            for command in &mut step.pipeline {
                for redirect in &mut command.redirects {
                    if let Redirect::Here { delimiter, body } = redirect {
                        self.read_heredoc(delimiter, body);
                    }
                }
            }
        }

        let mut last: Status = Ok(());
        self.interrupted = false;
        for step in steps {
            if step.only_if_ok && last.is_err() {
                continue;
            }
            last = self.exec_pipeline(&step.pipeline, step.background);
            // Ctrl+C stops the whole line, not just the running command.
            if self.should_exit || self.interrupted {
                break;
            }
        }
    }

    /// Reads lines into `body` until one equals `delimiter` or the input ends.
    fn read_heredoc(&mut self, delimiter: &str, body: &mut String) {
        loop {
            let _ = write!(stdout(), "{} ", colored!(31, ">"));

            let line = io::read_line(&self.stdin);
            match line {
                Ok(Some(line)) if line != delimiter => {
                    body.push_str(&line);
                    body.push('\n');
                }
                _ => return,
            }
        }
    }

    /// Spawns every command at once, each one's stdout piped into the next one's stdin,
    /// then waits for all of them. The status is the last command's.
    fn exec_pipeline(&mut self, pipeline: &[Command], background: bool) -> Status {
        // A lone builtin runs in the shell, so `cd` and `exit` affect it.
        if let [command] = pipeline
            && let Some(name) = command.args.first()
            && let Some(Kind::Builtin(run)) = commands::find(name)
        {
            return self.exec_builtin(run, command);
        }

        let mut base = task::fds().lock().clone();
        // Background jobs must not take keys from the prompt.
        if background
            && let Ok(null) = File::open(&crate::fs::Path::new("/dev/null").expect("valid path"))
        {
            base.set(io::STDIN, null);
        }
        let mut temps = Vec::new();
        let mut stages = Vec::new();
        let mut next_stdin = None;
        for (i, command) in pipeline.iter().enumerate() {
            let mut fds = base.clone();
            if let Some(read) = next_stdin.take() {
                fds.set(io::STDIN, read);
            }
            if i + 1 < pipeline.len() {
                let (read, write) = File::pipe();
                fds.set(io::STDOUT, write);
                next_stdin = Some(read);
            }
            // On failure `fds` is dropped, closing its pipe ends: the neighbors see EOF.
            stages.push(spawn(command, fds, &mut temps));
        }

        let ids: Vec<u64> = stages
            .iter()
            .filter_map(|stage| *stage.as_ref().ok()?)
            .collect();
        if background {
            return self.add_job(pipeline, ids, temps);
        }
        input::set_foreground(&ids);
        let mut status = Ok(());
        for stage in stages {
            status = match stage {
                Ok(Some(id)) => match task::wait(id) {
                    Some(0) => Ok(()),
                    Some(task::KILLED) => {
                        self.interrupted = true;
                        Err(Failed)
                    }
                    _ => Err(Failed),
                },
                Ok(None) => Ok(()),
                Err(failed) => Err(failed),
            };
        }
        input::set_foreground(&[]);
        io::remove_temps(temps);
        status
    }

    fn add_job(
        &mut self,
        pipeline: &[Command],
        ids: Vec<u64>,
        temps: Vec<crate::fs::Path>,
    ) -> Status {
        let Some(&last) = ids.last() else {
            io::remove_temps(temps);
            return Err(Failed);
        };
        let number = self.jobs.iter().map(|job| job.number).max().unwrap_or(0) + 1;
        let text = pipeline
            .iter()
            .map(|command| command.args.join(" "))
            .collect::<Vec<_>>()
            .join(" | ");
        writeln!(stdout(), "[{}] {}", number, last)?;
        self.jobs.push(Job {
            number,
            ids,
            temps,
            text,
        });
        Ok(())
    }

    /// Reports and forgets background jobs whose tasks have all exited.
    fn reap_jobs(&mut self) {
        let finished =
            |id: &u64| task::info(*id).is_none_or(|info| info.state == task::State::Dead);
        let (done, running): (Vec<Job>, Vec<Job>) = core::mem::take(&mut self.jobs)
            .into_iter()
            .partition(|job| job.ids.iter().all(finished));
        self.jobs = running;
        for job in done {
            let codes: Vec<Option<i32>> = job.ids.iter().map(|&id| task::wait(id)).collect();
            let status = match codes.last().copied().flatten() {
                Some(0) | None => String::from("Done"),
                Some(code) => alloc::format!("Exit {}", code),
            };
            let _ = writeln!(stdout(), "[{}]  {}  {}", job.number, status, job.text);
            io::remove_temps(job.temps);
        }
    }

    /// Applies the redirects to the shell's own descriptors while `run` runs.
    fn exec_builtin(&mut self, run: Builtin, command: &Command) -> Status {
        let fds = task::fds();
        let saved = fds.lock().clone();
        let mut table = saved.clone();
        let mut temps = Vec::new();
        for redirect in &command.redirects {
            if let Err(err) = io::redirect(&mut table, redirect, &mut temps) {
                io::remove_temps(temps);
                fail!("sh: {}: {}", redirect.target(), err);
            }
        }

        *fds.lock() = table;
        let args: Vec<&str> = command.args[1..].iter().map(String::as_str).collect();
        let status = run(self, &args);
        *fds.lock() = saved;

        io::remove_temps(temps);
        status
    }
}

fn find_executable(name: &str) -> Option<(crate::fs::Path, Arc<[u8]>)> {
    let candidates: Vec<crate::fs::Path> = if name.contains('/') {
        let path = if name.starts_with('/') {
            crate::fs::Path::new(name).ok()?
        } else {
            task::cwd().join(name)
        };
        alloc::vec![path]
    } else {
        alloc::vec![
            task::cwd().join(name),
            crate::fs::Path::root().join("bin").join(name),
        ]
    };

    for path in candidates {
        let Ok(file) = File::open(&path) else { continue };
        let Ok(bytes) = file.read_to_end() else { continue };
        if bytes.len() > MAX_ELF {
            continue;
        }
        return Some((path, Arc::from(bytes)));
    }
    None
}

const MAX_ELF: usize = 16 * 1024 * 1024;

/// Starts `command` in a task of its own with `fds`. `None` for a command of only redirects.
fn spawn(
    command: &Command,
    mut fds: FdTable,
    temps: &mut Vec<crate::fs::Path>,
) -> core::result::Result<Option<u64>, Failed> {
    for redirect in &command.redirects {
        if let Err(err) = io::redirect(&mut fds, redirect, temps) {
            fail!("sh: {}: {}", redirect.target(), err);
        }
    }

    let Some((name, args)) = command.args.split_first() else {
        return Ok(None); // Only redirects, like `> file`.
    };

    match commands::find(name) {
        // Kernel programs.
        Some(Kind::Program(run)) => {
            let args = args.to_vec();
            return Ok(Some(task::spawn_with_fds(name, fds, move || {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                task::exit_with(if run(&args).is_ok() { 0 } else { 1 })
            })));
        }
        Some(Kind::Builtin(_)) => fail!("sh: {}: cannot be used in a pipeline", name),
        None => {}
    }

    // Not a kernel command: look for an ELF in the current directory, then in /bin.
    let Some((path, image)) = find_executable(name) else {
        fail!("sh: {}: command not found", name);
    };

    // argv is NUL-separated, argv[0] first, every string NUL-terminated.
    let mut argv = Vec::new();
    for arg in core::iter::once(name).chain(args.iter()) {
        argv.extend_from_slice(arg.as_bytes());
        argv.push(0);
    }

    match crate::exec::spawn_elf_with_fds(path.as_str(), fds, image, argv) {
        Ok(id) => Ok(Some(id)),
        Err(err) => fail!("sh: {}: cannot execute: {:?}", name, err),
    }
}
