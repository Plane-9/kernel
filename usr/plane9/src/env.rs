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

pub fn args() -> Args {
    let sp = STACK.load(Ordering::Relaxed);
    let argc = if sp.is_null() {
        0
    } else {
        unsafe { *sp as usize }
    };
    Args { sp, argc, i: 0 }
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
