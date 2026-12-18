//! `/<uid>` takes `set <key>` or `check <key>`; nothing is readable.

use core::time::Duration;

use alloc::{collections::BTreeMap, string::ToString, sync::Arc, vec::Vec};
use fsp::{
    Attaching, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId, NodeKind,
    Owner, Permissions, Result,
};
use keys::{ITERATIONS, Key, KeyDb, SALT_LEN};
use spin::Mutex;

use super::backed::{Backing, Single};
use crate::{rng, task};

const ROOT: NodeId = NodeId(0);
const MAX_DELAY: u64 = 64;

pub struct KeysProvider(Arc<Keys>);

struct Keys {
    backing: Backing,
    db: Mutex<KeyDb>,
    failures: Mutex<BTreeMap<u32, u32>>,
}

static SHARED: Single<Keys> = Single::new();

pub fn check(uid: u32, secret: &str) -> Result<()> {
    SHARED
        .get()
        .ok_or(FileSystemError::PermissionDenied)?
        .check(uid, secret)
}

fn uid_of(node: NodeId) -> Result<u32> {
    match node.0.checked_sub(1) {
        Some(uid) => u32::try_from(uid).map_err(|_| FileSystemError::Stale),
        None => Err(FileSystemError::IsADirectory),
    }
}

fn node_of(uid: u32) -> NodeId {
    NodeId(uid as u64 + 1)
}

impl Keys {
    fn set(&self, uid: u32, secret: &str) -> Result<()> {
        if task::try_credentials().is_some_and(|cred| cred.uid != uid && cred.uid != 0) {
            return Err(FileSystemError::PermissionDenied);
        }
        let mut salt = [0; SALT_LEN];
        rng::fill(&mut salt);
        let key = Key::new(secret.as_bytes(), salt, ITERATIONS);

        let mut db = self.db.lock();
        db.insert(uid, key);
        self.backing.save(&db.serialize())
    }

    fn check(&self, uid: u32, secret: &str) -> Result<()> {
        let key = self.db.lock().get(uid);
        let matches = match key {
            Some(key) => key.matches(secret.as_bytes()),
            // A uid without a key costs a hash too, so timing does not tell it apart.
            None => {
                Key::new(secret.as_bytes(), [0; SALT_LEN], ITERATIONS);
                false
            }
        };
        if matches {
            self.failures.lock().remove(&uid);
            return Ok(());
        }

        let failures = {
            let mut failures = self.failures.lock();
            let count = failures.entry(uid).or_insert(0);
            *count = count.saturating_add(1);
            *count
        };
        let delay = (1u64 << (failures - 1).min(6)).min(MAX_DELAY);
        task::sleep(Duration::from_secs(delay));
        Err(FileSystemError::PermissionDenied)
    }
}

impl FileSystemProvider for KeysProvider {
    fn attach<A: Attaching>(args: &str, mut attaching: A) -> Result<Self> {
        let keys = SHARED.get_or_init(args, || {
            let (backing, meta) = Backing::open(&mut attaching, args)?;
            if meta.perms.to_bits() != 0 {
                return Err(FileSystemError::PermissionDenied);
            }
            let db = KeyDb::parse(&backing.load()?).map_err(|_| FileSystemError::InvalidData)?;
            Ok(Keys {
                backing,
                db: Mutex::new(db),
                failures: Mutex::new(BTreeMap::new()),
            })
        })?;
        Ok(Self(keys))
    }

    fn root(&self) -> Result<NodeId> {
        Ok(ROOT)
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        if node != ROOT {
            return Err(FileSystemError::NotADirectory);
        }
        // Every uid has a file, so walking tells nothing about who has a key.
        match name.parse::<u32>() {
            Ok(uid) if uid.to_string() == name => Ok(node_of(uid)),
            _ => Err(FileSystemError::NotFound),
        }
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let (kind, perms) = match uid_of(node) {
            Err(FileSystemError::IsADirectory) => (NodeData::Directory, 0o555),
            Ok(_) => (NodeData::File { size: None }, 0o222),
            Err(e) => return Err(e),
        };
        Ok(Metadata {
            kind,
            perms: Permissions::from_octal(perms),
            owner: Owner::default(),
            modified: None,
            generation: 0,
        })
    }

    fn read(&self, node: NodeId, _offset: u64, _buf: &mut [u8]) -> Result<usize> {
        uid_of(node)?;
        Err(FileSystemError::PermissionDenied)
    }

    fn read_dir(&self, node: NodeId, _cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        if node != ROOT {
            return Err(FileSystemError::NotADirectory);
        }
        for uid in self.0.db.lock().uids() {
            out.push(DirEntry {
                name: uid.to_string(),
                node: node_of(uid),
                kind: NodeKind::File,
            });
        }
        Ok(None)
    }

    fn write(&self, node: NodeId, _offset: u64, buf: &[u8]) -> Result<usize> {
        let uid = uid_of(node)?;
        let text = core::str::from_utf8(buf).map_err(|_| FileSystemError::InvalidData)?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        let (command, secret) = text
            .split_once(' ')
            .filter(|(_, secret)| !secret.is_empty())
            .ok_or(FileSystemError::InvalidArgument)?;
        match command {
            "set" => self.0.set(uid, secret)?,
            "check" => self.0.check(uid, secret)?,
            _ => return Err(FileSystemError::InvalidArgument),
        }
        Ok(buf.len())
    }
}
