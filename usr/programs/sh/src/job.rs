use alloc::vec::Vec;
use plane9::{fs::File, sys};

pub struct Job {
    pids: Vec<u64>,
}

impl Job {
    pub fn new() -> Self {
        Self { pids: Vec::new() }
    }

    pub fn execute(
        &mut self,
        path: &str,
        args: &[&str],
        fin: Option<File>,
        fout: Option<File>,
        ferr: Option<File>,
    ) {
        let pid = sys::fork().expect("failed to fork process");
        if pid == 0 {
            if let Some(fin) = fin {
                sys::dup2(fin.fd, 0).expect("Failed to redirect stdin");
            }
            if let Some(fout) = fout {
                sys::dup2(fout.fd, 1).expect("Failed to redirect stdout");
            }
            if let Some(ferr) = ferr {
                sys::dup2(ferr.fd, 2).expect("Failed to redirect stderr");
            }

            sys::exec(path, args).expect("failed to execute command");
        }

        self.pids.push(pid);
    }

    pub fn wait(&mut self) -> i32 {
        let mut status = 0;
        for pid in self.pids.drain(..) {
            status = sys::wait(pid, 0).expect("failed to wait for process");
        }
        status
    }

    pub fn finished(&self) -> bool {
        self.pids.is_empty()
    }
}
