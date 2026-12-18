#![no_std]
#![no_main]

extern crate alloc;
use alloc::{format, vec::Vec};
use plane9::{entry, env, eprintln, fs};

entry!(main);

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let [owner, paths @ ..] = args.as_slice() else {
        eprintln!("usage: chown [USER][:GROUP] PATH...");
        return;
    };
    if paths.is_empty() {
        eprintln!("usage: chown [USER][:GROUP] PATH...");
        return;
    }
    let (user, group) = owner.split_once(':').unwrap_or((owner, ""));
    let (Some(uid), Some(gid)) = (id("users", user), id("groups", group)) else {
        return;
    };
    if uid.is_none() && gid.is_none() {
        eprintln!("usage: chown [USER][:GROUP] PATH...");
        return;
    }

    for path in paths {
        if let Err(e) = fs::set_owner(path, uid, gid) {
            eprintln!("chown: {}: {}", path, e);
        }
    }
}

/// `Some(None)` when `name` is empty, `None` after reporting an unknown name.
fn id(kind: &str, name: &str) -> Option<Option<u32>> {
    if name.is_empty() {
        return Some(None);
    }
    if let Ok(id) = name.parse() {
        return Some(Some(id));
    }
    let path = format!("/etc/users/{}/{}/id", kind, name);
    match fs::read_to_string(path.as_str()).map(|id| id.trim().parse()) {
        Ok(Ok(id)) => Some(Some(id)),
        _ => {
            eprintln!("chown: unknown {}: {}", &kind[..kind.len() - 1], name);
            None
        }
    }
}
