#![no_std]
#![no_main]

extern crate alloc;

use alloc::{format, vec::Vec};
use plane9::{
    entry, eprintln,
    error::{Error, Result},
    fs::{self, OpenOptions},
    sys,
};

const COMMANDS: &str = "/dev/boot/commands";
const POWER: &str = "/dev/power";
const SHELL: &str = "/bin/sh";

entry!(main);

/// Runs the commands given to the kernel, then ends the machine with the first failure, or 0.
fn main() {
    let status = run_all().unwrap_or_else(|e| {
        eprintln!("testrun: {}", e);
        1
    });
    if let Err(e) = power_off(status) {
        eprintln!("testrun: cannot end the machine: {}", e);
        sys::exit(1);
    }
}

fn run_all() -> Result<i32> {
    for command in fs::read_to_string(COMMANDS)?.lines() {
        let status = run(command)?;
        if status != 0 {
            eprintln!("testrun: status {}: {}", status, command);
            return Ok(status);
        }
    }
    Ok(0)
}

fn run(command: &str) -> Result<i32> {
    let pid = sys::fork()?;
    if pid == 0 {
        let error = exec(command).err();
        eprintln!("testrun: cannot run {}: {:?}", command, error);
        sys::exit(126);
    }
    loop {
        match sys::wait(pid) {
            Err(Error::EINTR) => continue,
            result => return result,
        }
    }
}

/// Becomes the shell, without input so that no command waits for the keyboard. The shell is
/// in the userland repository, so without it this only runs a program with its arguments.
fn exec(command: &str) -> Result<()> {
    let null = OpenOptions::new().read(true).open("/dev/null")?;
    sys::dup2(null.fd, 0)?;
    null.close()?;
    match sys::exec(SHELL, &["sh", "-c", command]) {
        Err(Error::ENOENT) => {}
        result => return result,
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    let name = words.first().ok_or(Error::EINVAL)?;
    sys::exec(&format!("/bin/{}", name), &words)
}

fn power_off(status: i32) -> Result<()> {
    let status = u8::try_from(status).unwrap_or(u8::MAX);
    let power = OpenOptions::new().write(true).open(POWER)?;
    power.write(format!("off {}", status).as_bytes())?;
    Ok(())
}
