#![no_std]
#![no_main]

use plane9::{entry, print};

entry!(main);

fn main() {
    print!("\x1B[2J\x1B[H");
}
