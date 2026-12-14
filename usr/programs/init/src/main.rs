#![no_std]
#![no_main]

extern crate alloc;

use plane9::{entry, sys, println};

entry!(main);

fn main() {
    println!("init: starting init");

    loop {
        let pid = spawn_sh();
        sys::wait(pid, 0).expect("wait failed");
    }
}

fn spawn_sh() -> u64 {
    let pid = sys::fork().expect("fork failed");
    if pid == 0 {
        let path = "/bin/sh";
        let args = [path];
        sys::exec(path, &args).expect("exec failed");
    }
    pid
}
