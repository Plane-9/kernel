
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;

use plane9::{
    entry, fs,
    path::{self, PathBuf},
    println,
};

entry!(main);

fn remove_path(path: &PathBuf, recursive: bool) {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => {
            println!("rm: cannot access path");
            return;
        }
    };

    if metadata.is_symlink()
        || metadata.is_file()
        || metadata.is_attachment()
    {
        if fs::remove_file(path).is_err() {
            println!("rm: cannot remove file");
        }
    } else if metadata.is_dir() {
        if recursive {
            let mut entries = match fs::read_dir(path) {
                Ok(entries) => entries,
                Err(_) => {
                    println!("rm: cannot read directory");
                    return;
                }
            };

            while let Some(entry) = entries.next() {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        println!("rm: failed to read directory entry");
                        continue;
                    }
                };

                let name = entry.file_name();

                // Ignore special directory entries.
                if name == "." || name == ".." {
                    continue;
                }

                let child = path::absolute(
                    format!("{}/{}", path.display(), name)
                );

                match child {
                    Ok(child) => remove_path(&child, true),
                    Err(_) => println!("rm: invalid child path"),
                }
            }
        }

        if let Err(error) = fs::remove_dir(path) {
            println!("rm: cannot remove directory: {:?}", error);
        }
    } else {
        println!("rm: unsupported file type");
    }
}

fn main() {
    let mut recursive = false;
    let mut paths = alloc::vec::Vec::new();

    for arg in plane9::env::args().skip(1) {
        match arg {
            "-r" | "-R" | "--recursive" => recursive = true,
            _ => paths.push(arg),
        }
    }

    if paths.is_empty() {
        println!("rm: missing operand");
        return;
    }

    for arg in paths {
        let path = match path::absolute(arg) {
            Ok(path) => path,
            Err(_) => {
                println!("rm: invalid path");
                continue;
            }
        };

        if !path.exists() {
            println!("rm: cannot remove: file or directory not found");
            continue;
        }

        remove_path(&path, recursive);
    }
}
