#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec::Vec;
use plane9::{entry, eprintln, io::Stdout, sys};

entry!(main);

fn main() {
    let args = plane9::env::args();

    let mut line = args.into_iter().skip(1).collect::<Vec<_>>().join(" ");
    line.push('\n');
    // One write: control files take each write as a whole command.
    if let Err(e) = Stdout.write(line.as_bytes()) {
        eprintln!("echo: {}", e);
        sys::exit(1);
    }
}
