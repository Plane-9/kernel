mod cons;
mod null;
mod random;
mod time;

use crate::fs::providers::dev::Device;
use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    sync::Arc,
};
use plane9_fs::{FileSystemError, NodeId, Result};

static DEVICES: spin::RwLock<Registry> = spin::RwLock::new(Registry::new());

pub fn register_default_devices() -> Result<()> {
    null::register()?;
    cons::register()?;
    time::register()?;
    random::register()?;
    Ok(())
}

pub struct Registry {
    by_id: BTreeMap<NodeId, (String, Arc<dyn Device>)>,
    by_name: BTreeMap<String, NodeId>,
    next: u64,
}

impl Registry {
    const fn new() -> Self {
        Self {
            by_id: BTreeMap::new(),
            by_name: BTreeMap::new(),
            next: 1,
        }
    }

    pub fn get_by_id(&self, id: NodeId) -> Option<&(String, Arc<dyn Device>)> {
        self.by_id.get(&id)
    }

    pub fn get_by_name(&self, name: &str) -> Option<&(String, Arc<dyn Device>)> {
        self.by_name.get(name).and_then(|id| self.by_id.get(id))
    }

    pub fn get_device_node_id(&self, name: &str) -> Option<NodeId> {
        self.by_name.get(name).copied()
    }

    /// Devices with an id of at least `from`, in id order.
    pub fn entries_from(&self, from: NodeId) -> impl Iterator<Item = (NodeId, &str)> {
        self.by_id
            .range(from..)
            .map(|(&id, (name, _))| (id, name.as_str()))
    }

    pub fn register(&mut self, name: &str, dev: Arc<dyn Device>) -> Result<NodeId> {
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(FileSystemError::InvalidPath);
        }
        if self.by_name.contains_key(name) {
            return Err(FileSystemError::AlreadyExists);
        }
        let id = NodeId(self.next);
        self.next += 1;
        self.by_id.insert(id, (name.to_string(), dev));
        self.by_name.insert(name.to_string(), id);
        Ok(id)
    }
}

pub fn with_registry<R>(f: impl FnOnce(&Registry) -> R) -> R {
    let registry = DEVICES.read();
    f(&registry)
}

pub fn get_device_by_id(id: NodeId) -> Option<Arc<dyn Device>> {
    DEVICES.read().get_by_id(id).map(|(_, dev)| dev.clone())
}

pub fn get_device_by_name(name: &str) -> Option<Arc<dyn Device>> {
    DEVICES.read().get_by_name(name).map(|(_, dev)| dev.clone())
}

pub fn get_device_node_id(name: &str) -> Option<NodeId> {
    DEVICES.read().get_device_node_id(name)
}

pub fn register(name: &str, dev: Arc<dyn Device>) -> Result<NodeId> {
    DEVICES.write().register(name, dev)
}
