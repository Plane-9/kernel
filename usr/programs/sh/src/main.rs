#![no_std]
#![no_main]

extern crate alloc;

mod job;
mod lexer;
mod parser;

use alloc::string::String;
use plane9::{entry, env, eprintln, io::Stdin, path::PathBuf, print, println};

use crate::{
    lexer::{LexError, lex},
    parser::{Command, List, Parser},
};

entry!(main);

fn main() {
    let mut shell = Shell::new();
    shell.run();
}

struct Shell {
    previous_cwd: PathBuf,
    cwd: PathBuf,
    should_exit: bool,
}

impl Shell {
    pub fn new() -> Self {
        let cwd = env::current_dir();
        Self {
            previous_cwd: cwd.clone(),
            cwd,
            should_exit: false,
        }
    }

    pub fn run(&mut self) {
        while !self.should_exit {
            self.print_prompt();

            let list = match self.read_line() {
                Some(list) => list,
                None => continue,
            };
        }
    }

    fn print_prompt(&self) {
        print!("{}> ", self.cwd.display());
    }

    fn read_line(&self) -> Option<List> {
        let mut line = String::new();
        let tokens;
        loop {
            match Stdin.read_line(&mut line) {
                Ok(_) => {}
                Err(e) => {
                    eprintln!("sh: error reading line: {:?}", e);
                }
            }
            match lex(&line) {
                Ok(tks) => {
                    tokens = tks;
                    break;
                }
                Err(LexError::ReadNextLine) => {
                    line.push('\n');
                    continue;
                }
                Err(e) => {
                    eprintln!("sh: error: {:?}", e);
                    return None;
                }
            }
        }

        if tokens.is_empty() {
            return None;
        }

        let mut parser = Parser::new(tokens);
        match parser.parse() {
            Ok(list) => Some(list),
            Err(e) => {
                eprintln!("sh: error: {:?}", e);
                None
            }
        }
    }
}
