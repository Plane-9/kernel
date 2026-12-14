#![no_std]
#![no_main]

extern crate alloc;
use plane9::{entry, print};

entry!(main);

fn main() {
    print!("\x1B[2J\x1B[H");
}
