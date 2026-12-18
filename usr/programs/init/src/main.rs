#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use plane9::{
    entry, env, eprintln,
    error::Result,
    fs::{self, OpenOptions, Permissions},
    sys,
};

entry!(main);

const SYS: &[u8] = b"user:sys:0:0:/:/bin/sh\ngroup:sys:0:\n";

fn main() {
    if let Some(root) = env::args().find_map(|arg| arg.strip_prefix("root=")) {
        if let Err(e) = attach_root(root) {
            eprintln!("init: cannot attach {} at /: {}", root, e);
        }
    }
    for (provider, mode, initial) in [("users", 0o644, SYS), ("keys", 0, &[][..])] {
        if let Err(e) = start(provider, mode, initial) {
            eprintln!("init: cannot start /etc/{}: {}", provider, e);
        }
    }

    loop {
        let pid = spawn_login();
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

fn start(provider: &str, mode: u32, initial: &[u8]) -> Result<()> {
    let path = format!("/etc/{}", provider);
    let db = format!("{}.db", path);
    fs::create_dir_all("/etc")?;
    if fs::metadata(&db).is_err() {
        let file = OpenOptions::new().write(true).create(true).open(&db)?;
        file.write(initial)?;
    }
    fs::set_permissions(&db, Permissions::from_mode(mode))?;
    if fs::metadata(&path).is_err() {
        fs::attach(&path, &format!("//:{}/:{}", provider, db))?;
    }
    // Walking into it starts the provider, bound to the file as init sees it.
    fs::metadata(&path)?;
    Ok(())
}

fn spawn_login() -> u64 {
    let pid = sys::fork().expect("fork failed");
    if pid == 0 {
        let path = "/bin/login";
        let args = [path];
        sys::exec(path, &args).expect("exec failed");
    }
    pid
}
