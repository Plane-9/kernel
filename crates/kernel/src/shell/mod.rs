// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, vec::Vec, format};

use crate::{
    colored,
    fs::{File, Path, Result},
    print, println,
};

mod commands;
mod io;
mod parse;
mod coreutils;

use io::{Failed, Io, Status, fail};
use parse::{Command, Redirect};

pub struct Shell {
    should_exit: bool,
    current_dir: Path,
    stdin: File,
    user: &'static str, //TODO: add correst structs
    host: &'static str,
    privilege: char,
}

impl Shell {
    pub fn new() -> Result<Self> {
        Ok(Self {
            should_exit: false,
            current_dir: Path::root(),
            stdin: File::open(&Path::new(io::CONSOLE)?)?,
            user: "root",
            host: "plane9VM",
            privilege: '#',
        })
    }

    pub fn run(&mut self) {
        while !self.should_exit {
            let prompt = format!("[{}@{}:{}]{} ", self.user, self.host, self.current_dir, self.privilege);
            print!("{}", colored!(32, prompt));
            match io::read_line(&mut self.stdin) {
                Ok(Some(line)) => self.exec_line(&line),
                Ok(None) => println!(), // Ctrl+D at the prompt
                Err(err) => println!("sh: {}: {}", io::CONSOLE, err),
            }
        }
    }

    pub fn exit(&mut self) {
        self.should_exit = true;
    }

    pub fn set_current_dir(&mut self, dir: Path) {
        self.current_dir = dir;
    }

    pub fn current_dir(&self) -> &Path {
        &self.current_dir
    }

    fn exec_line(&mut self, line: &str) {
        let mut steps = match parse::parse(line) {
            Ok(steps) => steps,
            Err(err) => return println!("sh: {}", err),
        };
        // Like other shells, read every here-document before running anything.
        for step in &mut steps {
            for redirect in &mut step.command.redirects {
                if let Redirect::Here { delimiter, body } = redirect {
                    self.read_heredoc(delimiter, body);
                }
            }
        }

        let mut last: Status = Ok(());
        for step in steps {
            if step.only_if_ok && last.is_err() {
                continue;
            }
            last = self.exec(&step.command);
            if self.should_exit {
                break;
            }
        }
    }

    /// Reads lines into `body` until one equals `delimiter` or the input ends.
    fn read_heredoc(&mut self, delimiter: &str, body: &mut String) {
        loop {
            print!("{} ", colored!(31, ">"));
            match io::read_line(&mut self.stdin) {
                Ok(Some(line)) if line != delimiter => {
                    body.push_str(&line);
                    body.push('\n');
                }
                _ => return,
            }
        }
    }

    fn exec(&mut self, command: &Command) -> Status {
        let mut io = match Io::console() {
            Ok(io) => io,
            Err(err) => {
                println!("sh: {}: {}", io::CONSOLE, err);
                return Err(Failed);
            }
        };
        for redirect in &command.redirects {
            if let Err(err) = io.redirect(&self.current_dir, redirect) {
                fail!(io, "sh: {}: {}", redirect.target(), err);
            }
        }

        let Some((name, args)) = command.args.split_first() else {
            return Ok(()); // Only redirects, like `> file`.
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match commands::find(name) {
            Some(run) => run(self, &mut io, &args),
            None => fail!(io, "sh: {}: command not found", name),
        }
    }
}
