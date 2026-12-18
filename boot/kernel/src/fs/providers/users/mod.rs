//! `/users/<name>/{id,group,home,shell}` and `/groups/<name>/{id,members/<user>}`.

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use fsp::{
    Attaching, Credentials, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData,
    NodeId, NodeKind, Owner, Permissions, Result,
};
use spin::Mutex;
use users::UserDb;

use super::{
    backed::{Backing, Single},
    keys,
};
use crate::task;

pub struct UsersProvider(Arc<Users>);

struct Users {
    backing: Backing,
    db: Mutex<UserDb>,
    nodes: Mutex<Nodes>,
}

static SHARED: Single<Users> = Single::new();

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Entry {
    Root,
    Users,
    Groups,
    User(String),
    Field(String, Field),
    Auth(String),
    Group(String),
    GroupId(String),
    Members(String),
    Member(String, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Id,
    Group,
    Home,
    Shell,
}

const FIELDS: [(&str, Field); 4] = [
    ("id", Field::Id),
    ("group", Field::Group),
    ("home", Field::Home),
    ("shell", Field::Shell),
];

#[derive(Default)]
struct Nodes {
    ids: BTreeMap<Entry, NodeId>,
    entries: Vec<Entry>,
}

impl Nodes {
    fn id(&mut self, entry: Entry) -> NodeId {
        if let Some(&id) = self.ids.get(&entry) {
            return id;
        }
        let id = NodeId(self.entries.len() as u64);
        self.entries.push(entry.clone());
        self.ids.insert(entry, id);
        id
    }

    fn entry(&self, node: NodeId) -> Result<Entry> {
        self.entries
            .get(node.0 as usize)
            .cloned()
            .ok_or(FileSystemError::Stale)
    }
}

fn error(e: users::Error) -> FileSystemError {
    match e {
        users::Error::Malformed => FileSystemError::InvalidData,
        users::Error::InvalidName | users::Error::InvalidValue => FileSystemError::InvalidArgument,
        users::Error::Exists => FileSystemError::AlreadyExists,
        users::Error::NotFound => FileSystemError::NotFound,
        users::Error::InUse => FileSystemError::NotEmpty,
        users::Error::NoIds => FileSystemError::NoSpace,
    }
}

fn exists(db: &UserDb, entry: &Entry) -> bool {
    match entry {
        Entry::Root | Entry::Users | Entry::Groups => true,
        Entry::User(name) | Entry::Field(name, _) | Entry::Auth(name) => db.user(name).is_some(),
        Entry::Group(name) | Entry::GroupId(name) | Entry::Members(name) => {
            db.group(name).is_some()
        }
        Entry::Member(group, user) => db
            .group(group)
            .is_some_and(|group| group.members.contains(user)),
    }
}

fn kind(entry: &Entry) -> NodeKind {
    match entry {
        Entry::Field(..) | Entry::Auth(_) | Entry::GroupId(_) | Entry::Member(..) => NodeKind::File,
        _ => NodeKind::Directory,
    }
}

impl Users {
    fn node(&self, entry: Entry) -> NodeId {
        self.nodes.lock().id(entry)
    }

    fn entry(&self, node: NodeId) -> Result<Entry> {
        let entry = self.nodes.lock().entry(node)?;
        if exists(&self.db.lock(), &entry) {
            Ok(entry)
        } else {
            Err(FileSystemError::NotFound)
        }
    }

    fn content(&self, entry: &Entry) -> Result<String> {
        let db = self.db.lock();
        let value = match entry {
            Entry::Field(name, field) => {
                let user = db.user(name).ok_or(FileSystemError::NotFound)?;
                match field {
                    Field::Id => user.uid.to_string(),
                    Field::Group => db.group_name(user.gid).unwrap_or_default().to_string(),
                    Field::Home => user.home.clone(),
                    Field::Shell => user.shell.clone(),
                }
            }
            Entry::GroupId(name) => db
                .group(name)
                .ok_or(FileSystemError::NotFound)?
                .gid
                .to_string(),
            Entry::Member(..) => return Ok(String::new()),
            Entry::Auth(_) => return Err(FileSystemError::PermissionDenied),
            _ => return Err(FileSystemError::IsADirectory),
        };
        Ok(value + "\n")
    }

    fn children(&self, entry: &Entry) -> Result<Vec<(String, Entry)>> {
        let db = self.db.lock();
        let children = match entry {
            Entry::Root => alloc::vec![
                ("users".to_string(), Entry::Users),
                ("groups".to_string(), Entry::Groups),
            ],
            Entry::Users => db
                .users()
                .map(|(name, _)| (name.to_string(), Entry::User(name.to_string())))
                .collect(),
            Entry::Groups => db
                .groups()
                .map(|(name, _)| (name.to_string(), Entry::Group(name.to_string())))
                .collect(),
            Entry::User(name) => FIELDS
                .iter()
                .map(|&(file, field)| (file.to_string(), Entry::Field(name.clone(), field)))
                .chain([("auth".to_string(), Entry::Auth(name.clone()))])
                .collect(),
            Entry::Group(name) => alloc::vec![
                ("id".to_string(), Entry::GroupId(name.clone())),
                ("members".to_string(), Entry::Members(name.clone())),
            ],
            Entry::Members(name) => db
                .group(name)
                .ok_or(FileSystemError::NotFound)?
                .members
                .iter()
                .map(|user| (user.clone(), Entry::Member(name.clone(), user.clone())))
                .collect(),
            _ => return Err(FileSystemError::NotADirectory),
        };
        Ok(children)
    }

    fn auth(&self, name: &str, key: &str) -> Result<()> {
        let user = self
            .db
            .lock()
            .user(name)
            .cloned()
            .ok_or(FileSystemError::NotFound)?;
        keys::check(user.uid, key)?;
        let groups = self.db.lock().groups_of(name);
        task::set_credentials(Credentials {
            uid: user.uid,
            gid: user.gid,
            groups,
        });
        Ok(())
    }

    fn change(&self, f: impl FnOnce(&mut UserDb) -> users::Result<()>) -> Result<()> {
        let mut db = self.db.lock();
        let mut changed = db.clone();
        f(&mut changed).map_err(error)?;
        self.backing.save(&changed.serialize())?;
        *db = changed;
        Ok(())
    }
}

impl FileSystemProvider for UsersProvider {
    fn attach<A: Attaching>(args: &str, mut attaching: A) -> Result<Self> {
        let users = SHARED.get_or_init(args, || {
            let (backing, _) = Backing::open(&mut attaching, args)?;
            let db = UserDb::parse(&backing.load()?).map_err(error)?;
            let mut nodes = Nodes::default();
            nodes.id(Entry::Root);
            Ok(Users {
                backing,
                db: Mutex::new(db),
                nodes: Mutex::new(nodes),
            })
        })?;
        Ok(Self(users))
    }

    fn root(&self) -> Result<NodeId> {
        Ok(NodeId(0))
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        let entry = self.0.entry(node)?;
        let (_, child) = self
            .0
            .children(&entry)?
            .into_iter()
            .find(|(child, _)| child == name)
            .ok_or(FileSystemError::NotFound)?;
        Ok(self.0.node(child))
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let entry = self.0.entry(node)?;
        let (kind, perms) = match (kind(&entry), &entry) {
            (NodeKind::Directory, _) => (NodeData::Directory, 0o755),
            (_, Entry::Field(_, Field::Id) | Entry::GroupId(_) | Entry::Member(..)) => {
                (NodeData::File { size: None }, 0o444)
            }
            (_, Entry::Auth(_)) => (NodeData::File { size: None }, 0o222),
            _ => (NodeData::File { size: None }, 0o644),
        };
        Ok(Metadata {
            kind,
            perms: Permissions::from_octal(perms),
            owner: Owner::default(),
            modified: None,
            generation: 0,
        })
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let content = self.0.content(&self.0.entry(node)?)?;
        let rest = content
            .as_bytes()
            .get(offset as usize..)
            .unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn read_dir(&self, node: NodeId, _cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        let entry = self.0.entry(node)?;
        for (name, child) in self.0.children(&entry)? {
            out.push(DirEntry {
                name,
                kind: kind(&child),
                node: self.0.node(child),
            });
        }
        Ok(None)
    }

    fn write(&self, node: NodeId, _offset: u64, buf: &[u8]) -> Result<usize> {
        let entry = self.0.entry(node)?;
        let text = core::str::from_utf8(buf).map_err(|_| FileSystemError::InvalidData)?;
        let value = text.strip_suffix('\n').unwrap_or(text);
        let (name, field) = match entry {
            Entry::Field(name, field) => (name, field),
            Entry::Auth(name) => {
                self.0.auth(&name, value)?;
                return Ok(buf.len());
            }
            _ => return Err(FileSystemError::PermissionDenied),
        };
        self.0.change(|db| match field {
            Field::Id => Err(users::Error::InvalidValue),
            Field::Group => db.set_group(&name, value),
            Field::Home => db.set_home(&name, value),
            Field::Shell => db.set_shell(&name, value),
        })?;
        Ok(buf.len())
    }

    fn create(
        &self,
        parent: NodeId,
        name: &str,
        data: NodeData,
        _perms: Permissions,
        _owner: Owner,
    ) -> Result<NodeId> {
        let parent = self.0.entry(parent)?;
        let child = match (&parent, &data) {
            (Entry::Users, NodeData::Directory) => {
                self.0.change(|db| db.add_user(name).map(drop))?;
                Entry::User(name.to_string())
            }
            (Entry::Groups, NodeData::Directory) => {
                self.0.change(|db| db.add_group(name).map(drop))?;
                Entry::Group(name.to_string())
            }
            (Entry::Members(group), NodeData::File { .. }) => {
                self.0.change(|db| db.add_member(group, name))?;
                Entry::Member(group.clone(), name.to_string())
            }
            _ => return Err(FileSystemError::PermissionDenied),
        };
        Ok(self.0.node(child))
    }

    fn remove(&self, parent: NodeId, name: &str) -> Result<()> {
        match self.0.entry(parent)? {
            Entry::Users => self.0.change(|db| db.remove_user(name)),
            Entry::Groups => self.0.change(|db| db.remove_group(name)),
            Entry::Members(group) => self.0.change(|db| db.remove_member(&group, name)),
            _ => Err(FileSystemError::PermissionDenied),
        }
    }
}
