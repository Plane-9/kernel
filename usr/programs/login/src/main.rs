#![no_std]
#![no_main]

extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use plane9::{
    entry, env, eprintln,
    error::Result,
    fs::{self, OpenOptions},
    io::Stdin,
    print, println, sys,
};

entry!(main);

const USERS: &str = "/etc/adm/users";
const KEYS: &str = "/etc/keys";
const CONSCTL: &str = "/dev/consctl";
const MAX_NAME: usize = 32;

fn main() {
    // A login that died while reading a password must not leave the next one blind.
    set_echo(true);
    console(b"raw=off");
    console(b"sig=on");
    console(b"crnl=on");
    console(b"cursor=block");
    let user = match has_key(0) {
        Ok(true) => log_in(),
        Ok(false) => first_key(),
        Err(e) => {
            eprintln!("login: cannot read {}: {}", KEYS, e);
            let _ = sys::sleep(5000);
            sys::exit(1);
        }
    };

    let home = field(&user, "home").unwrap_or_else(|| "/".to_string());
    let is_dir = fs::metadata(&home).is_ok_and(|meta| meta.is_dir());
    if !is_dir || env::set_current_dir(&home).is_err() {
        println!("No home directory {}, starting in /.", home);
        let _ = env::set_current_dir("/");
    }

    let shell = field(&user, "shell").unwrap_or_else(|| "/bin/sh".to_string());
    let mut args: Vec<&str> = Vec::new();
    args.push(&shell);
    for arg in env::args().skip(1) {
        args.push(arg);
    }
    let ours = ["HOME=", "USER=", "SHELL="];
    let set = [
        format!("HOME={}", home),
        format!("USER={}", user),
        format!("SHELL={}", shell),
    ];
    let mut vars: Vec<&str> = env::vars()
        .filter(|var| !ours.iter().any(|name| var.starts_with(name)))
        .collect();
    vars.extend(set.iter().map(String::as_str));
    if let Err(e) = sys::exec_with_env(&shell, &args, &vars) {
        eprintln!("login: cannot run {}: {}", shell, e);
        sys::exit(1);
    }
}

fn log_in() -> String {
    loop {
        let user = prompt("user");
        let key = prompt_hidden("password");
        if valid_name(&user) && !key.is_empty() && authenticate(&user, &key) {
            return user;
        }
        println!("Login incorrect.");
    }
}

fn authenticate(user: &str, key: &str) -> bool {
    let auth = OpenOptions::new()
        .write(true)
        .open(format!("{}/{}/auth", USERS, user));
    match auth {
        Ok(auth) => auth.write(key.as_bytes()).is_ok() && is_now(user),
        Err(_) => {
            // Unknown users fail as slowly as wrong keys, so failures tell nothing apart.
            let _ = sys::sleep(1000);
            false
        }
    }
}

/// Whether this process really runs as `user` now.
fn is_now(user: &str) -> bool {
    let uid = field(user, "id");
    let current = fs::read_to_string("/proc/self/user")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("uid ").map(ToString::to_string))
        });
    uid.is_some() && uid == current
}

fn first_key() -> String {
    println!("sys has no password yet. Choose one to finish setting up.");
    loop {
        let key = prompt_hidden("new password for sys");
        if key.is_empty() {
            println!("The password cannot be empty.");
            continue;
        }
        if prompt_hidden("again") != key {
            println!("The passwords do not match.");
            continue;
        }
        match set_key(0, &key) {
            Ok(()) => return "sys".to_string(),
            Err(e) => {
                eprintln!("login: cannot set the password: {}", e);
                sys::exit(1);
            }
        }
    }
}

fn set_key(uid: u32, key: &str) -> Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .open(format!("{}/{}", KEYS, uid))?;
    file.write(format!("set {}", key).as_bytes())?;
    Ok(())
}

fn has_key(uid: u32) -> Result<bool> {
    let uid = uid.to_string();
    Ok(fs::read_dir(KEYS)?
        .filter_map(|entry| entry.ok())
        .any(|entry| entry.file_name() == uid))
}

fn field(user: &str, name: &str) -> Option<String> {
    let value = fs::read_to_string(format!("{}/{}/{}", USERS, user, name)).ok()?;
    Some(value.trim_end().to_string()).filter(|value| !value.is_empty())
}

fn prompt(name: &str) -> String {
    print!("{}: ", name);
    let mut line = String::new();
    if Stdin.read_line(&mut line).is_err() {
        return String::new();
    }
    line.trim_end_matches('\r').to_string()
}

fn prompt_hidden(name: &str) -> String {
    set_echo(false);
    let line = prompt(name);
    set_echo(true);
    line
}

fn set_echo(on: bool) {
    console(if on { b"echo=on" } else { b"echo=off" });
}

fn console(command: &[u8]) {
    if let Ok(ctl) = OpenOptions::new().write(true).open(CONSCTL) {
        let _ = ctl.write(command);
    }
}

fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
