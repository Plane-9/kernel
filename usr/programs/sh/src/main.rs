#![no_std]
#![no_main]

extern crate alloc;

mod executor;
mod lexer;
mod parser;

use alloc::{format, string::String};
use plane9::{
    entry, env, eprintln, error::Error, fs, fs::OpenOptions, io::Stdin, note, path::PathBuf, print,
    sys,
};

use crate::{
    lexer::{LexError, lex},
    parser::{List, Parser},
};

entry!(main);

fn main() {
    let _ = note::notify(on_note);
    let mut shell = Shell::new();
    shell.run();
    sys::exit(shell.status);
}

/// Ctrl+C interrupts the job, not the shell.
fn on_note(note: &str) {
    if note != "interrupt" {
        sys::exit(1);
    }
}

fn set_cursor(shape: &str) {
    console_control(&format!("cursor={}", shape));
}

pub fn console_control(command: &str) {
    if let Ok(ctl) = OpenOptions::new().write(true).open("/dev/consctl") {
        let _ = ctl.write(command.as_bytes());
    }
}

/// The process group Ctrl+C interrupts, 0 if none.
pub fn foreground() -> u64 {
    fs::read_to_string("/dev/consctl")
        .ok()
        .and_then(|state| {
            state
                .lines()
                .find_map(|line| line.strip_prefix("fg=")?.parse().ok())
        })
        .unwrap_or(0)
}

pub struct Shell {
    pub previous_cwd: PathBuf,
    pub cwd: PathBuf,
    pub should_exit: bool,
    pub status: i32,
    /// Jobs get the console's Ctrl+C: false in background jobs.
    pub foreground: bool,
}

impl Shell {
    fn new() -> Self {
        let cwd = env::current_dir();
        Self {
            previous_cwd: cwd.clone(),
            cwd,
            should_exit: false,
            status: 0,
            foreground: matches!(foreground(), 0) || sys::getpgrp().ok() == Some(foreground()),
        }
    }

    fn run(&mut self) {
        while !self.should_exit {
            print!("{}> ", self.cwd.display());
            set_cursor("block");
            let list = self.read_list();
            set_cursor("off");
            if let Some(list) = list {
                self.execute(&list);
            }
        }
    }

    fn read_list(&mut self) -> Option<List> {
        let mut line = String::new();
        let tokens = loop {
            match Stdin.read_line(&mut line) {
                Ok(0) => {
                    // End of input
                    if !line.is_empty() {
                        eprintln!("sh: unexpected end of input");
                        self.status = 2;
                    }
                    self.should_exit = true;
                    return None;
                }
                Ok(_) => {}
                Err(Error::EINTR) => return None,
                Err(e) => {
                    eprintln!("sh: error reading line: {}", e);
                    return None;
                }
            }
            match lex(&line) {
                Ok(tokens) => break tokens,
                Err(LexError::ReadNextLine) => {
                    if !line.ends_with('\n') {
                        line.push('\n');
                    }
                    print!("> ");
                }
                Err(e) => {
                    eprintln!("sh: error: {:?}", e);
                    self.status = 2;
                    return None;
                }
            }
        };

        match Parser::new(tokens).parse() {
            Ok(list) => Some(list),
            Err(e) => {
                eprintln!("sh: error: {}", e);
                self.status = 2;
                None
            }
        }
    }
}
