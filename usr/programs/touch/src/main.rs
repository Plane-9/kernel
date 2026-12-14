#![no_std]
#![no_main]

extern crate alloc;
use plane9::{entry, fs::File, path};

entry!(main);

fn main() {
    let contains_flag_c = plane9::env::args().filter(|arg| *arg == "-c").count() > 0;

    for arg in plane9::env::args().skip(1) {
        let path = path::absolute(arg).expect("It's all fucker up");
        if !path.exists() && !contains_flag_c {
            File::create(path).expect("Arquivo já existente");
        }
    }
}
