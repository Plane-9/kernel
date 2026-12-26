use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use fsp::{
    Attaching, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId, Result, StatChanges,
};
use spin::Mutex;

use crate::fs;

pub struct Backing {
    provider: Arc<dyn FileSystemProvider>,
    node: NodeId,
}

impl Backing {
    pub fn open<A: Attaching>(attaching: &mut A, path: &str) -> Result<(Self, Metadata)> {
        let (provider, node) = attaching.node(path)?;
        let meta = provider.stat(node)?;
        if !matches!(meta.kind, NodeData::File { .. }) {
            return Err(FileSystemError::InvalidArgument);
        }
        Ok((Self { provider, node }, meta))
    }

    pub fn load(&self) -> Result<Vec<u8>> {
        let size = self.provider.stat(self.node)?.size();
        fs::read_whole(size, usize::MAX, |offset, buf| {
            self.provider.read(self.node, offset, buf)
        })
    }

    // TODO: not atomic, a crash while writing can leave the file damaged.
    pub fn save(&self, data: &[u8]) -> Result<()> {
        let mut written = 0;
        while written < data.len() {
            match self
                .provider
                .write(self.node, written as u64, &data[written..])?
            {
                0 => return Err(FileSystemError::WriteZero),
                n => written += n,
            }
        }
        let changes = StatChanges {
            size: Some(data.len() as u64),
            ..Default::default()
        };
        self.provider.set_stat(self.node, &changes)
    }
}

/// One state per provider type: attaching it again on another file is refused.
pub struct Single<T>(Mutex<Option<(String, Arc<T>)>>);

impl<T> Single<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn get(&self) -> Option<Arc<T>> {
        self.0.lock().as_ref().map(|(_, state)| state.clone())
    }

    pub fn get_or_init(&self, args: &str, init: impl FnOnce() -> Result<T>) -> Result<Arc<T>> {
        let mut single = self.0.lock();
        if let Some((path, state)) = &*single {
            return if path == args {
                Ok(state.clone())
            } else {
                Err(FileSystemError::PermissionDenied)
            };
        }
        let state = Arc::new(init()?);
        *single = Some((args.to_string(), state.clone()));
        Ok(state)
    }
}
