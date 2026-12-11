// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, sync::Arc, vec::Vec};
use core::fmt::Write;

use crate::{
    colored,
    fs::{File, Result},
    task::{self, FdTable},
};

mod commands;
mod coreutils;
mod io;
mod parse;

use commands::{Builtin, Kind};
use io::{Failed, Status, fail, stdout};
use parse::{Command, Redirect};

pub struct Shell {
    should_exit: bool,
    stdin: Arc<File>,
    user: &'static str, //TODO: add correst structs
    host: &'static str,
    privilege: char,
}

impl Shell {
    pub fn new() -> Result<Self> {
        Ok(Self {
            should_exit: false,
            stdin: io::file(io::STDIN)?,
            user: "root",
            host: "plane9VM",
            privilege: '#',
        })
    }

    pub fn run(&mut self) {
        while !self.should_exit {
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
        for step in steps {
            if step.only_if_ok && last.is_err() {
                continue;
            }
            last = self.exec_pipeline(&step.pipeline);
            if self.should_exit {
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
    fn exec_pipeline(&mut self, pipeline: &[Command]) -> Status {
        // A lone builtin runs in the shell, so `cd` and `exit` affect it.
        if let [command] = pipeline
            && let Some(name) = command.args.first()
            && let Some(Kind::Builtin(run)) = commands::find(name)
        {
            return self.exec_builtin(run, command);
        }

        let base = task::fds().lock().clone();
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

        let mut status = Ok(());
        for stage in stages {
            status = match stage {
                Ok(Some(id)) if task::wait(id) == Some(0) => Ok(()),
                Ok(Some(_)) => Err(Failed),
                Ok(None) => Ok(()),
                Err(failed) => Err(failed),
            };
        }
        io::remove_temps(temps);
        status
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
    let run = match commands::find(name) {
        Some(Kind::Program(run)) => run,
        Some(Kind::Builtin(_)) => fail!("sh: {}: cannot be used in a pipeline", name),
        None => fail!("sh: {}: command not found", name),
    };

    let args = args.to_vec();
    Ok(Some(task::spawn_with_fds(name, fds, move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        task::exit_with(if run(&args).is_ok() { 0 } else { 1 })
    })))
}
