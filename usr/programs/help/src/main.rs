#![no_std]
#![no_main]

extern crate alloc;
use plane9::{entry, print, println, sys};

entry!(main);

fn main() {
    println!("This is plane9, a file oriented operating system.");
    print!("Commands: ");
    let pid = sys::fork().expect("Failed to fork");
    if pid == 0 {
        sys::exec("/bin/ls", &["/bin/"]).expect("Failed to exec: ls");
    }
}
