use alloc::{string::String, vec::Vec};

use crate::{console, println, terminal::Terminal};

pub fn exec(term: &mut Terminal, command: String) {
    for command in command.lines().flat_map(|line| line.split("&&")).filter(|cmd| !cmd.is_empty()) {
        let parts = command.split_whitespace().collect::<Vec<&str>>();

        let command = match parts.first() {
            Some(cmd) => *cmd,
            None => return, // No command entered
        };

        match command {
            "exit" => term.close(),
            "help" => println!("This is plane9, a file oriented operational system."),
            "clear" => console::clear(),
            c => println!("Command not found: {}", c),
        }
    }
}
