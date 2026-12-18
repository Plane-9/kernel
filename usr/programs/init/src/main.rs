#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use plane9::{
    entry, env, eprintln,
    error::Result,
    fs::{self, File, OpenOptions, Permissions},
    sys,
};

entry!(main);

const KEYS_DB: &str = "/etc/keys.db";
const KEYS: &str = "/etc/keys";

fn main() {
    if let Some(root) = env::args().find_map(|arg| arg.strip_prefix("root=")) {
        if let Err(e) = attach_root(root) {
            eprintln!("init: cannot attach {} at /: {}", root, e);
        }
    }
    if let Err(e) = start_keys() {
        eprintln!("init: cannot start {}: {}", KEYS, e);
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

fn start_keys() -> Result<()> {
    fs::create_dir_all("/etc")?;
    if fs::metadata(KEYS_DB).is_err() {
        File::create(KEYS_DB)?;
    }
    fs::set_permissions(KEYS_DB, Permissions::from_mode(0))?;
    if fs::metadata(KEYS).is_err() {
        fs::attach(KEYS, &format!("//:keys/:{}", KEYS_DB))?;
    }
    // Walking into it starts the provider, bound to the file as init sees it.
    fs::metadata(KEYS)?;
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
