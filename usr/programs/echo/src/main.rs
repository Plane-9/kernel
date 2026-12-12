#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec::Vec;
use plane9::{entry, println};

entry!(main);

fn main() {
    let args = plane9::env::args();

    let string = args.into_iter().skip(1).collect::<Vec<_>>().join(" ");
    println!("{string}");
}
