use core::sync::atomic::{AtomicPtr, Ordering};

use crate::{
    error::Result,
    fs::{self, OpenOptions},
    path::{self, PathBuf},
};

static STACK: AtomicPtr<u64> = AtomicPtr::new(core::ptr::null_mut());

pub(crate) unsafe fn init(sp: *const u64) {
    STACK.store(sp as *mut u64, Ordering::Relaxed);
}

/// The value the kernel passed for `key`, one of `abi::aux`, after envp.
pub(crate) fn aux(key: u64) -> Option<u64> {
    let sp = STACK.load(Ordering::Relaxed);
    if sp.is_null() {
        return None;
    }
    unsafe {
        let mut p = sp.add(1 + *sp as usize + 1);
        while *p != 0 {
            p = p.add(1);
        }
        p = p.add(1);
        while *p != abi::aux::END {
            if *p == key {
                return Some(*p.add(1));
            }
            p = p.add(2);
        }
    }
    None
}

pub fn args() -> Args {
    let sp = STACK.load(Ordering::Relaxed);
    let argc = if sp.is_null() {
        0
    } else {
        unsafe { *sp as usize }
    };
    Args { sp, argc, i: 0 }
}

/// The environment this process was started with, as `NAME=value` strings.
pub fn vars() -> Args {
    let sp = STACK.load(Ordering::Relaxed);
    if sp.is_null() {
        return args();
    }
    unsafe {
        let start = sp.add(1 + *sp as usize + 1);
        let mut count = 0;
        while *start.add(count) != 0 {
            count += 1;
        }
        // `Args` skips the word before its first string.
        Args {
            sp: start.sub(1),
            argc: count,
            i: 0,
        }
    }
}

pub struct Args {
    sp: *const u64,
    argc: usize,
    i: usize,
}

impl Iterator for Args {
    type Item = &'static str;
    fn next(&mut self) -> Option<&'static str> {
        if self.i >= self.argc {
            return None;
        }
        let p = unsafe { *self.sp.add(1 + self.i) } as *const u8;
        self.i += 1;
        let mut len = 0;
        unsafe {
            while *p.add(len) != 0 {
                len += 1;
            }
        }
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(p, len) }).ok()
    }
}

pub fn current_dir() -> PathBuf {
    PathBuf::from(
        fs::read_to_string("/proc/self/cwd")
            .expect("failed to read current directory")
            .trim_end_matches("\n"),
    )
}

pub fn set_current_dir<P: AsRef<str>>(path: P) -> Result<()> {
    let path = path::absolute(path.as_ref())?;
    let cwd = OpenOptions::new().write(true).open("/proc/self/cwd")?;
    cwd.write(path.as_str().as_bytes())?;
    Ok(())
}
