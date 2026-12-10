use alloc::{string::String, vec, vec::Vec};
use plane9_fs::{Node, NodeData, Permissions};

use crate::{console, fs::with_vfs, println, terminal::Terminal};

fn get_current_node(term: &Terminal) -> Result<Node, crate::fs::FileSystemError> {
    with_vfs(|vfs| vfs.resolve(term.get_current_dir()))
}

pub fn exec(term: &mut Terminal, command: String) {
    for command in command
        .lines()
        .flat_map(|line| line.split("&&"))
        .filter(|cmd| !cmd.is_empty())
    {
        let parts = command.split_whitespace().collect::<Vec<&str>>();

        let command = match parts.first() {
            Some(cmd) => *cmd,
            None => return, // No command entered
        };

        let args = &parts[1..];

        match command {
            "exit" => term.close(),
            "help" => println!("This is plane9, a file oriented operational system."),
            "clear" => console::clear(),
            "ls" => {
                with_vfs(|vfs| {
                    let current_dir = term.get_current_dir();
                    let curr_node = match vfs.resolve(current_dir) {
                        Ok(node) => node,
                        Err(err) => {
                            println!("Error resolving current directory: {:?}", err);
                            return;
                        }
                    };

                    let mut dirs = vec![];
                    match vfs.read_dir(curr_node, 0, &mut dirs) {
                        Ok(_) => {}
                        Err(err) => {
                            println!("Error reading directory: {:?}", err);
                            return;
                        }
                    }

                    println!("Contents of {}:", current_dir);
                    for entry in dirs {
                        println!("{}", entry.name);
                    }
                });
            }
            "mkdir" => {
                if args.len() != 1 {
                    println!("Missing directory name.");
                    println!("Usage: mkdir <directory_name>");
                    return;
                }

                let dir_name = args[0];
                let current_dir = match get_current_node(term) {
                    Ok(node) => node,
                    Err(err) => {
                        println!("Error getting current directory: {:?}", err);
                        return;
                    }
                };

                with_vfs(|vfs| {
                    match vfs.create(
                        current_dir,
                        dir_name,
                        NodeData::Directory,
                        Permissions::from_octal(0o755),
                    ) {
                        Ok(_) => {},
                        Err(err) => println!("Error creating directory: {:?}", err),
                    }
                })
            }
            c => println!("Command not found: {}", c),
        }
    }
}
