// SPDX-License-Identifier: MPL-2.0

//! Absolute, normalized paths.

use alloc::{string::String, vec::Vec};
use core::fmt;

use crate::contract::{FileSystemError, Result};

/// An absolute path in normal form: starts with `/`, has no empty, `.` or `..` components,
/// and no trailing slash (except the root itself, `/`).
///
/// `..` is applied as text (`/a/b/..` becomes `/a`), like a shell's `cd`. When `b` is a
/// symlink, that can differ from where the VFS would land; `Vfs::locate` gives the real one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Path(String);

impl Path {
    /// `/`
    pub fn root() -> Self {
        Path(String::from("/"))
    }

    /// Parses an absolute path, normalizing it. Relative paths are `InvalidPath`;
    /// use `join` on a base path for those.
    pub fn new(path: &str) -> Result<Self> {
        if path.starts_with('/') {
            Ok(Self::root().join(path))
        } else {
            Err(FileSystemError::InvalidPath)
        }
    }

    /// Appends `other` to this path. An absolute `other` replaces it. `..` above the root
    /// stays at the root.
    pub fn join(&self, other: &str) -> Path {
        let mut parts: Vec<&str> = if other.starts_with('/') {
            Vec::new()
        } else {
            self.components().collect()
        };
        for component in other.split('/') {
            match component {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                name => parts.push(name),
            }
        }
        Self::from_components(parts)
    }

    /// Builds a path from components that are already valid names.
    pub(crate) fn from_components<'a>(components: impl IntoIterator<Item = &'a str>) -> Path {
        let mut path = String::new();
        for component in components {
            path.push('/');
            path.push_str(component);
        }
        if path.is_empty() {
            path.push('/');
        }
        Path(path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }

    /// The names between the slashes: `/a/b` yields `a`, `b`; `/` yields nothing.
    pub fn components(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.0.split('/').filter(|c| !c.is_empty())
    }

    /// The last component, or `None` for `/`.
    pub fn file_name(&self) -> Option<&str> {
        self.split().map(|(_, name)| name)
    }

    /// The path without its last component, or `None` for `/`.
    pub fn parent(&self) -> Option<Path> {
        self.split().map(|(parent, _)| parent)
    }

    /// The parent and the last component, or `None` for `/`.
    pub fn split(&self) -> Option<(Path, &str)> {
        if self.is_root() {
            return None;
        }
        let (parent, name) = self
            .0
            .rsplit_once('/')
            .expect("normalized paths start with /");
        let parent = if parent.is_empty() {
            Self::root()
        } else {
            Path(String::from(parent))
        };
        Some((parent, name))
    }

    /// Whether `base` is this path or one of its ancestors, comparing whole components:
    /// `/ab` does not start with `/a`.
    pub fn starts_with(&self, base: &Path) -> bool {
        let mut mine = self.components();
        base.components()
            .all(|component| mine.next() == Some(component))
    }
}

impl Default for Path {
    fn default() -> Self {
        Self::root()
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Path {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
