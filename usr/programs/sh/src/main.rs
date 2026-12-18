#![no_std]
#![no_main]

extern crate alloc;

mod executor;
mod lexer;
mod parser;

use alloc::{format, string::String};
use plane9::{entry, env, eprintln, fs::OpenOptions, io::Stdin, path::PathBuf, print, sys};

use crate::{
    lexer::{LexError, lex},
    parser::{List, Parser},
};

entry!(main);

fn main() {
    let mut shell = Shell::new();
    shell.run();
    sys::exit(shell.status);
}

fn set_cursor(shape: &str) {
    if let Ok(ctl) = OpenOptions::new().write(true).open("/dev/consctl") {
        let _ = ctl.write(format!("cursor {}", shape).as_bytes());
    }
}

pub struct Shell {
    pub previous_cwd: PathBuf,
    pub cwd: PathBuf,
    pub should_exit: bool,
    pub status: i32,
}

impl Shell {
    fn new() -> Self {
        let cwd = env::current_dir();
        Self {
            previous_cwd: cwd.clone(),
            cwd,
            should_exit: false,
            status: 0,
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
