#![no_std]
#![no_main]

extern crate alloc;
use plane9::{entry, fs, path};

entry!(main);

fn main() {
    let args = plane9::env::args();

    for arg in args.skip(1) {
        let path = path::absolute(arg).expect("It's all fucker up");
        fs::create_dir(path).expect("mkdir: failed to create directory {path}");
    }
}
