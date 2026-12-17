#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec::Vec;
use plane9::{
    entry, env, eprintln,
    fs::{self, Permissions},
};

entry!(main);

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let [mode, paths @ ..] = args.as_slice() else {
        eprintln!("usage: chmod MODE PATH...");
        return;
    };
    if paths.is_empty() {
        eprintln!("usage: chmod MODE PATH...");
        return;
    }
    let mode = match u32::from_str_radix(mode, 8) {
        Ok(mode) if mode <= 0o777 => mode,
        _ => {
            eprintln!("chmod: invalid mode '{}': use octal, like 644", mode);
            return;
        }
    };

    for path in paths {
        if let Err(e) = fs::set_permissions(path, Permissions::from_mode(mode)) {
            eprintln!("chmod: {}: {}", path, e);
        }
    }
}
