use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    sync::Arc,
};
use fsp::{FileSystemError, Result};

use crate::fs::providers::dev::{Device, registry::register};

/// Marks a prefix taken by a device without an index, such as `lo`.
const UNINDEXED: u32 = u32::MAX;

/// Names devices after a prefix and keeps what each name stands for.
pub struct DeviceIndexingScheme<T: Clone> {
    next: BTreeMap<String, u32>,
    values: BTreeMap<String, T>,
}

impl<T: Clone> DeviceIndexingScheme<T> {
    pub const fn new() -> Self {
        Self {
            next: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }

    /// Registers `<prefix><index><suffix>` with the prefix's next index, and returns that name.
    pub fn register(
        &mut self,
        prefix: &str,
        suffix: &str,
        value: T,
        device: Arc<dyn Device>,
    ) -> Result<String> {
        let index = self.next.get(prefix).copied().unwrap_or(0);
        if index == UNINDEXED {
            return Err(FileSystemError::AlreadyExists);
        }
        let name = format!("{prefix}{index}{suffix}");
        self.add(&name, value, device)?;
        self.next.insert(prefix.to_string(), index + 1);
        Ok(name)
    }

    /// Registers `name` as it is. It cannot then be used as a prefix.
    pub fn register_unindexed(
        &mut self,
        name: &str,
        value: T,
        device: Arc<dyn Device>,
    ) -> Result<String> {
        if self.next.contains_key(name) {
            return Err(FileSystemError::AlreadyExists);
        }
        self.add(name, value, device)?;
        self.next.insert(name.to_string(), UNINDEXED);
        Ok(name.to_string())
    }

    /// Fails with `AlreadyExists` if any device has this name.
    fn add(&mut self, name: &str, value: T, device: Arc<dyn Device>) -> Result<()> {
        register(name, device)?;
        self.values.insert(name.to_string(), value);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<T> {
        self.values.get(name).cloned()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, T)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone()))
    }
}
