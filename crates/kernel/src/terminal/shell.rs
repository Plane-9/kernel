use alloc::{string::String, vec, vec::Vec};
use plane9_fs::NodeData;

use crate::{
    colored, console,
    fs::{self, FileSystemError, NodeKind, PathExt},
    print, println,
    terminal::Terminal,
};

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
                let path = term
                    .get_current_dir()
                    .join(args.first().copied().unwrap_or("."));
                match fs::read_dir(&path) {
                    Ok(entries) => {
                        for entry in &entries {
                            match entry.kind {
                                NodeKind::Directory | NodeKind::Attachment => {
                                    print!("{}  ", colored!(34, entry.name))
                                }
                                _ => print!("{}  ", entry.name),
                            }
                        }
                        if !entries.is_empty() {
                            println!();
                        }
                    }
                    Err(err) => println!("ls: {}: {}", path, err),
                }
            }
            "mkdir" => {
                if args.len() != 1 {
                    println!("Missing directory name.");
                    println!("Usage: mkdir <directory_name>");
                    return;
                }

                let path = term.get_current_dir().join(args[0]);
                if let Err(err) = fs::create_dir(&path) {
                    println!("mkdir: {}: {}", path, err);
                }
            }
            "cd" => {
                let target = term
                    .get_current_dir()
                    .join(args.first().copied().unwrap_or("/"));

                match fs::locate(&target) {
                    Ok(located) if located.path.is_dir() => term.set_current_dir(located.path),
                    Ok(_) => println!("cd: {}: {}", target, FileSystemError::NotADirectory),
                    Err(err) => println!("cd: {}: {}", target, err),
                }
            }
            "pwd" => println!("{}", term.get_current_dir()),
            "cat" => {
                if args.len() != 1 {
                    println!("Missing file name.");
                    println!("Usage: cat <file_name>");
                    return;
                }

                let path = term.get_current_dir().join(args[0]);
                let stat = match path.stat() {
                    Ok(stat) => stat,
                    Err(err) => {
                        println!("cat: {}: {}", path, err);
                        return;
                    }
                };

                let size = match stat.kind {
                    NodeData::File { size } => size.unwrap_or(0),
                    _ => {
                        println!("cat: {}: not a file", path);
                        return;
                    }
                };

                let mut buf = vec![0u8; size as usize];
                let read = match fs::read(&path, 0, &mut buf) {
                    Ok(read) => read,
                    Err(err) => {
                        println!("cat: {}: {}", path, err);
                        return;
                    }
                };

                if read > 0 {
                    match core::str::from_utf8(&buf[..read]) {
                        Ok(text) => println!("{}", text),
                        Err(_) => println!("cat: {}: invalid UTF-8 data", path),
                    }
                }
            }
            "touch" => {
                if args.len() != 1 {
                    println!("Missing file name.");
                    println!("Usage: touch <file_name>");
                    return;
                }

                let path = term.get_current_dir().join(args[0]);
                if let Err(err) = fs::write_all(&path, &[]) {
                    println!("touch: {}: {}", path, err);
                }
            }
            "echo" => {
                let text = args.join(" ");
                match text.split_once(">") {
                    None => println!("{}", text),
                    Some((content, file)) => {
                        let path = term.get_current_dir().join(file.trim());
                        if let Err(err) = fs::write_all(&path, content.trim().as_bytes()) {
                            println!("echo: {}: {}", path, err);
                        }
                    }
                }
            }
            "rm" => {
                if args.len() != 1 {
                    println!("Missing file or directory name.");
                    println!("Usage: rm <file_or_directory_name>");
                    return;
                }

                let path = term.get_current_dir().join(args[0]);
                if let Err(err) = fs::remove(&path) {
                    println!("rm: {}: {}", path, err);
                }
            }
            c => println!("Command not found: {}", c),
        }
    }
}
