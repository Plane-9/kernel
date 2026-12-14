#![no_std]
#![no_main]

extern crate alloc;

mod lexer;
mod parser;

use alloc::string::String;
use plane9::{entry, env, eprintln, io::Stdin, print, println};

use crate::lexer::{LexError, lex};

entry!(main);

fn main() {
    'outer: loop {
        let cwd = env::current_dir();
        print!("{}> ", cwd.display());
        let mut raw_command = String::new();
        let tokens;
        loop {
            let line = read_line();
            raw_command.push_str(&line);
            match lex(&raw_command) {
                Ok(tks) => {
                    tokens = tks;
                    break;
                }
                Err(LexError::ReadNextLine) => {
                    raw_command.push('\n');
                    continue;
                }
                Err(e) => {
                    eprintln!("sh: error: {:?}", e);
                    continue 'outer;
                }
            }
        }

        println!("Tokens: {:#?}", tokens);
    }
}

fn read_line() -> String {
    let mut line = String::new();
    match Stdin.read_line(&mut line) {
        Ok(_) => {}
        Err(e) => {
            eprintln!("sh: error reading line: {:?}", e);
        }
    }
    line
}
