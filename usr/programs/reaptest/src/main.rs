#![no_std]
#![no_main]

use plane9::{entry, println};

entry!(main);

fn main() {
    if plane9::env::args().nth(1) == Some("child") {
        plane9::sys::exit(0);
    }

    for _ in 0..1000 {
        let pid = match plane9::sys::spawn("/bin/reaptest", &["/bin/reaptest", "child"], &[]) {
            Ok(pid) => pid,
            Err(error) => {
                println!("reaptest: spawn failed: {error:?}");
                plane9::sys::exit(1);
            }
        };
        match plane9::sys::wait(pid, 0) {
            Ok(0) => {}
            Ok(status) => {
                println!("reaptest: child exited with {status}");
                plane9::sys::exit(1);
            }
            Err(error) => {
                println!("reaptest: wait failed: {error:?}");
                plane9::sys::exit(1);
            }
        }
    }

    println!("reaptest: 1000 spawn/wait cycles passed");
}
