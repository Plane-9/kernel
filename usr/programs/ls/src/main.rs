#![no_std]
#![no_main]

extern crate alloc;
use alloc::{format, string::String};
use plane9::{
    entry, env, eprintln,
    fs::{self, Permissions},
    path, print, println,
};

entry!(main);

const DIR_COLOR: u8 = 94;
const LINK_COLOR: u8 = 96;
const EXEC_COLOR: u8 = 92;
const BROKEN_COLOR: u8 = 91;

fn format_with_color(name: &str, color: u8) -> String {
    format!("\x1b[1;{}m{}\x1b[0m", color, name)
}

fn is_executable(perms: &Permissions) -> bool {
    perms.owner().execute || perms.group().execute || perms.other().execute
}

fn main() {
    let path = if let Some(path) = env::args().nth(1) {
        path::absolute(path).unwrap()
    } else {
        env::current_dir()
    };

    let dirs = match fs::read_dir(&path) {
        Ok(dirs) => dirs,
        Err(_) => {
            eprintln!("ls: failed to read directory");
            return;
        }
    };

    for dir in dirs {
        match dir {
            Ok(entry) => match entry {
                e if e.is_dir() || e.is_attachment() => {
                    print!("{}  ", format_with_color(&e.file_name(), DIR_COLOR))
                }
                e if e.is_file() => {
                    let is_exec = if let Ok(md) = fs::metadata(path.join(e.file_name())) {
                        is_executable(&md.permissions())
                    } else {
                        false
                    };

                    if is_exec {
                        print!("{}  ", format_with_color(&e.file_name(), EXEC_COLOR))
                    } else {
                        print!("{}  ", e.file_name())
                    }
                }
                e if e.is_symlink() => {
                    print!("{}  ", format_with_color(&e.file_name(), LINK_COLOR))
                }
                _ => unreachable!(),
            },
            Err(e) => {
                eprintln!("ls: failed to read directory entry: {:?}", e);
                return;
            }
        }
    }

    println!();
}
