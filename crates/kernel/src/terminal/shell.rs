use alloc::{string::String, vec::Vec};

use crate::{console, println, terminal::Terminal};

pub fn exec(term: &mut Terminal, command: String) {
    let parts = command.split_whitespace().collect::<Vec<&str>>();

    let command = match parts.first() {
        Some(cmd) => *cmd,
        None => return, // No command entered
    };

    match command {
        "exit" => term.close(),
        "help" => println!("Ninguem vem te ajudar, desista dos seus sonhso e morra!!"),
        "clear" => console::clear(),
        c => println!("Command not found: {}", c),
    }
}