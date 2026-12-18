#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use plane9::{entry, env, eprintln, error::Result, fs::OpenOptions, sys};

entry!(main);

fn main() {
    if let Some(root) = env::args().find_map(|arg| arg.strip_prefix("root=")) {
        if let Err(e) = attach_root(root) {
            eprintln!("init: cannot attach {} at /: {}", root, e);
        }
    }

    loop {
        let pid = spawn_sh();
        sys::wait(pid).expect("wait failed");
    }
}

fn attach_root(root: &str) -> Result<()> {
    // Opened once: the disk may hide /proc behind its own empty directory.
    let ctrl = OpenOptions::new().write(true).open("/proc/self/ctrl")?;
    ctrl.write(format!("attach B / {}", root).as_bytes())?;
    ctrl.write(b"attach R /dev //:dev")?;
    ctrl.write(b"attach R /proc //:proc")?;
    Ok(())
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
