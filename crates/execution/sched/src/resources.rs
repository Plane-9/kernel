use alloc::sync::Arc;
use fsp::Credentials;
use spin::Mutex;
use vfs::{Namespace, Path};

use crate::FdTable;

#[derive(Debug, Clone, Copy, Default)]
pub struct Share {
    pub fds: bool,
    pub ns: bool,
    pub cwd: bool,
}

pub struct Resources<F> {
    pub fds: Arc<Mutex<FdTable<F>>>,
    /// Copy-on-write, so readers take a snapshot instead of holding the lock.
    pub ns: Arc<Mutex<Arc<Namespace>>>,
    pub cwd: Arc<Mutex<Path>>,
    pub cred: Arc<Mutex<Arc<Credentials>>>,
}

impl<F> Clone for Resources<F> {
    fn clone(&self) -> Self {
        Self {
            fds: self.fds.clone(),
            ns: self.ns.clone(),
            cwd: self.cwd.clone(),
            cred: self.cred.clone(),
        }
    }
}

impl<F> Resources<F> {
    pub fn new() -> Self {
        Self {
            fds: Arc::new(Mutex::new(FdTable::new())),
            ns: Arc::new(Mutex::new(Arc::new(Namespace::new()))),
            cwd: Arc::new(Mutex::new(Path::root())),
            cred: Arc::new(Mutex::new(Arc::new(Credentials::default()))),
        }
    }

    pub fn fork(&self, share: Share) -> Self {
        Self {
            fds: fork(&self.fds, share.fds),
            ns: fork(&self.ns, share.ns),
            cwd: fork(&self.cwd, share.cwd),
            cred: fork(&self.cred, false),
        }
    }

    /// Copies the namespace and cwd and uses `fds` as the open files.
    pub fn with_fds(&self, fds: FdTable<F>) -> Self {
        Self {
            fds: Arc::new(Mutex::new(fds)),
            ns: fork(&self.ns, false),
            cwd: fork(&self.cwd, false),
            cred: fork(&self.cred, false),
        }
    }
}

fn fork<T: Clone>(res: &Arc<Mutex<T>>, share: bool) -> Arc<Mutex<T>> {
    if share {
        res.clone()
    } else {
        Arc::new(Mutex::new(res.lock().clone()))
    }
}
