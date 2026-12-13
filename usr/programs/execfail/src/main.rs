#![no_std]
#![no_main]

use plane9::{entry, println};

entry!(main);

fn main() {
    if plane9::env::args().nth(1).as_deref() == Some("success") {
        match plane9::sys::exec("/bin/echo", &["/bin/echo", "successful", "exec"]) {
            Err(error) => {
                println!("execfail: successful exec failed: {error:?}");
                plane9::sys::exit(1);
            }
            Ok(()) => {
                println!("execfail: successful exec returned");
                plane9::sys::exit(1);
            }
        }
    }

    match plane9::sys::exec("/bin/does-not-exist", &["/bin/does-not-exist"]) {
        Err(error) if error == plane9::error::Error::ENOENT => {
            println!("execfail: failed exec returned to caller");
        }
        Err(error) => {
            println!("execfail: unexpected error: {error:?}");
            plane9::sys::exit(1);
        }
        Ok(()) => {
            println!("execfail: unexpected success");
            plane9::sys::exit(1);
        }
    }
}
