mod boot;
mod cons;
pub(super) mod disk;
pub(super) mod net;
mod null;
mod power;
mod random;
mod time;

use crate::fs::providers::dev::{Device, node::DevNode};
use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    sync::Arc,
};
use fsp::{FileSystemError, NodeId, Result};

static DEVICES: spin::RwLock<Registry> = spin::RwLock::new(Registry::new());

pub fn register_default_devices() -> Result<()> {
    null::register()?;
    cons::register()?;
    time::register()?;
    random::register()?;
    boot::register()?;
    power::register()?;
    Ok(())
}

pub struct Registry {
    by_id: BTreeMap<u32, (String, Arc<dyn Device>)>,
    by_name: BTreeMap<String, u32>,
    next: u32,
}

/// Whether `name` can be a single path component.
fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/')
}

impl Registry {
    const fn new() -> Self {
        Self {
            by_id: BTreeMap::new(),
            by_name: BTreeMap::new(),
            next: 1,
        }
    }

    pub fn get_by_id(&self, id: u32) -> Option<&(String, Arc<dyn Device>)> {
        self.by_id.get(&id)
    }

    pub fn get_by_name(&self, name: &str) -> Option<&(String, Arc<dyn Device>)> {
        self.by_name.get(name).and_then(|id| self.by_id.get(id))
    }

    pub fn get_device_id(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).copied()
    }

    /// Devices with an id of at least `from`, in id order.
    pub fn entries_from(&self, from: u32) -> impl Iterator<Item = (u32, &str, &dyn Device)> {
        self.by_id
            .range(from..)
            .map(|(&id, (name, dev))| (id, name.as_str(), dev.as_ref()))
    }

    pub fn register(&mut self, name: &str, dev: Arc<dyn Device>) -> Result<NodeId> {
        if !is_valid_name(name) {
            return Err(FileSystemError::InvalidPath);
        }
        if self.by_name.contains_key(name) {
            return Err(FileSystemError::AlreadyExists);
        }
        if let Some(files) = dev.files() {
            for (i, file) in files.iter().enumerate() {
                if !is_valid_name(file) {
                    return Err(FileSystemError::InvalidPath);
                }
                if files[..i].contains(file) {
                    return Err(FileSystemError::AlreadyExists);
                }
            }
        }
        let id = self.next;
        self.next = id.checked_add(1).ok_or(FileSystemError::Unsupported)?;
        self.by_id.insert(id, (name.to_string(), dev));
        self.by_name.insert(name.to_string(), id);
        Ok(DevNode::Device(id).encode())
    }
}

pub fn with_registry<R>(f: impl FnOnce(&Registry) -> R) -> R {
    let registry = DEVICES.read();
    f(&registry)
}

pub fn get_device_by_id(id: u32) -> Option<Arc<dyn Device>> {
    DEVICES.read().get_by_id(id).map(|(_, dev)| dev.clone())
}

pub fn get_device_by_name(name: &str) -> Option<Arc<dyn Device>> {
    DEVICES.read().get_by_name(name).map(|(_, dev)| dev.clone())
}

pub fn get_device_id(name: &str) -> Option<u32> {
    DEVICES.read().get_device_id(name)
}

pub fn register(name: &str, dev: Arc<dyn Device>) -> Result<NodeId> {
    DEVICES.write().register(name, dev)
}
