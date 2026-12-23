use alloc::{collections::BTreeSet, sync::Arc, vec::Vec};

pub type Fd = usize;

pub struct FdTable<F> {
    table: Vec<Option<Arc<F>>>,
    cloexec: BTreeSet<Fd>,
}

impl<F> Clone for FdTable<F> {
    fn clone(&self) -> Self {
        Self {
            table: self.table.clone(),
            cloexec: self.cloexec.clone(),
        }
    }
}
impl<F> Default for FdTable<F> {
    fn default() -> Self {
        Self {
            table: Vec::new(),
            cloexec: BTreeSet::new(),
        }
    }
}

impl<F> FdTable<F> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `file` in the lowest free descriptor, unless all `abi::MAX_FDS` are taken.
    pub fn insert(&mut self, file: F) -> Option<Fd> {
        self.insert_shared(Arc::new(file))
    }

    fn insert_shared(&mut self, file: Arc<F>) -> Option<Fd> {
        if let Some(fd) = self.table.iter().position(Option::is_none) {
            self.table[fd] = Some(file);
            return Some(fd);
        }
        if self.table.len() >= abi::MAX_FDS {
            return None;
        }
        self.table.push(Some(file));
        Some(self.table.len() - 1)
    }

    fn insert_shared_at(&mut self, fd: Fd, file: Arc<F>) {
        if self.table.len() <= fd {
            self.table.resize(fd + 1, None);
        }
        self.table[fd] = Some(file);
    }

    /// Release the table's lock before using the file: reads can block.
    pub fn get(&self, fd: Fd) -> Option<Arc<F>> {
        self.table.get(fd)?.clone()
    }

    /// Puts `file` at `fd`, closing what was there.
    pub fn set(&mut self, fd: Fd, file: F) {
        if self.table.len() <= fd {
            self.table.resize(fd + 1, None);
        }
        self.table[fd] = Some(Arc::new(file));
    }

    pub fn remove(&mut self, fd: Fd) -> Option<Arc<F>> {
        self.cloexec.remove(&fd);
        self.table.get_mut(fd)?.take()
    }

    /// Whether `fd` is closed by exec; `None` if it is not open.
    pub fn cloexec(&self, fd: Fd) -> Option<bool> {
        self.table.get(fd)?.as_ref()?;
        Some(self.cloexec.contains(&fd))
    }

    pub fn set_cloexec(&mut self, fd: Fd, on: bool) -> Option<()> {
        self.table.get(fd)?.as_ref()?;
        if on {
            self.cloexec.insert(fd);
        } else {
            self.cloexec.remove(&fd);
        }
        Some(())
    }

    /// Closes the close-on-exec descriptors. The files are returned so the caller can
    /// drop them after releasing the table's lock.
    pub fn close_on_exec(&mut self) -> Vec<Arc<F>> {
        let marked = core::mem::take(&mut self.cloexec);
        marked
            .into_iter()
            .filter_map(|fd| self.remove(fd))
            .collect()
    }

    /// Duplicates the file descriptor `fd` to the lowest free descriptor, returning it.
    pub fn dup(&mut self, fd: Fd) -> Option<Fd> {
        let file = self.get(fd)?;
        self.insert_shared(file)
    }

    /// Makes `to` the same open file as `from`, closing what `to` held.
    pub fn dup_to(&mut self, from: Fd, to: Fd) -> Option<()> {
        let file = self.get(from)?;
        if to >= abi::MAX_FDS {
            return None;
        }
        self.cloexec.remove(&to);
        self.insert_shared_at(to, file);
        Some(())
    }

    /// Open descriptors, in order.
    pub fn fds(&self) -> impl Iterator<Item = (Fd, &Arc<F>)> {
        self.table
            .iter()
            .enumerate()
            .filter_map(|(fd, file)| Some((fd, file.as_ref()?)))
    }

    pub fn clone_with_fdmap(&self, fdmap: &[(u64, u64)]) -> Self {
        let mut new = Self::new();
        for &(from, to) in fdmap {
            if let Some(file) = self.get(from as usize) {
                new.insert_shared_at(to as usize, file);
            }
        }
        new
    }
}
