#![no_std]
#![no_main]

extern crate alloc;
use plane9::{
    entry, fs,
    path::{self, PathBuf},
    println,
};

entry!(main);

fn delete_folder_recurssive(path: &PathBuf) {
    let dirs = fs::read_dir(path);
    if dirs.iter().count() == 0 {
        return;
    }
    delete_folder_recurssive(path);
    if fs::metadata(path).unwrap().is_file() {
        fs::remove_file(path).expect("failed to remove file");
    } else if fs::metadata(path).unwrap().is_dir() {
        fs::remove_dir(path).expect("failed to remove dir");
    } else if fs::metadata(path).unwrap().is_symlink() {
        fs::remove_file(path).expect("failed to remove symlink");
    } else if fs::metadata(path).unwrap().is_attachment() {
        fs::remove_file(path).expect("failed to remove attachment");
    }
}

fn main() {
    let args = plane9::env::args().filter(|arg| *arg != "-r");
    let contains_flag_r = plane9::env::args().filter(|arg| *arg == "-r").count() > 0;

    for arg in args.skip(1) {
        let path = path::absolute(arg).expect("It's all fucker up");
        let exists = path.exists();
        if !exists {
            println!("file/folder not found");
            break;
        }
        if !contains_flag_r {
            fs::remove_dir(path).expect("rm: could not delete the file");
        } else {
            delete_folder_recurssive(&path);
        }
    }
}
