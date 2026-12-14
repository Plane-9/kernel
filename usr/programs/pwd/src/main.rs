#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec::Vec;
use plane9::{entry, eprintln, println};

entry!(main);

fn main() {
    if plane9::env::args().collect::<Vec<_>>().len() > 1 {
        eprintln!("pwd: too many arguments");
        return;
    }

    let dir = plane9::env::current_dir();

    println!("{}", dir.display());
}
