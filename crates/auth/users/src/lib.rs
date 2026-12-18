//! Lines are `user:name:uid:gid:home:shell` and `group:name:gid:member,member`.

#![cfg_attr(not(test), no_std)]
extern crate alloc;

use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::{String, ToString},
    vec::Vec,
};

pub const FIRST_ID: u32 = 1000;
const MAX_NAME: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Malformed,
    InvalidName,
    InvalidValue,
    Exists,
    NotFound,
    InUse,
    NoIds,
}

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub gid: u32,
    pub members: BTreeSet<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UserDb {
    users: BTreeMap<String, User>,
    groups: BTreeMap<String, Group>,
}

impl UserDb {
    pub fn parse(text: &[u8]) -> Result<Self> {
        let text = core::str::from_utf8(text).map_err(|_| Error::Malformed)?;
        let mut db = Self::default();
        for line in text.lines().filter(|line| !line.is_empty()) {
            db.parse_line(line).ok_or(Error::Malformed)?;
        }
        for user in db.users.values() {
            db.group_name(user.gid).ok_or(Error::Malformed)?;
        }
        Ok(db)
    }

    fn parse_line(&mut self, line: &str) -> Option<()> {
        let fields: Vec<&str> = line.split(':').collect();
        match fields.as_slice() {
            ["user", name, uid, gid, home, shell] => {
                let uid = uid.parse().ok()?;
                if !valid_name(name) || !valid_path(home) || !valid_path(shell) {
                    return None;
                }
                if self.users.values().any(|user| user.uid == uid) {
                    return None;
                }
                let user = User {
                    uid,
                    gid: gid.parse().ok()?,
                    home: home.to_string(),
                    shell: shell.to_string(),
                };
                self.users
                    .insert(name.to_string(), user)
                    .is_none()
                    .then_some(())
            }
            ["group", name, gid, members] => {
                let gid = gid.parse().ok()?;
                let members: BTreeSet<String> = members
                    .split(',')
                    .filter(|member| !member.is_empty())
                    .map(ToString::to_string)
                    .collect();
                if !valid_name(name) || !members.iter().all(|member| valid_name(member)) {
                    return None;
                }
                if self.group_name(gid).is_some() {
                    return None;
                }
                let group = Group { gid, members };
                self.groups
                    .insert(name.to_string(), group)
                    .is_none()
                    .then_some(())
            }
            _ => None,
        }
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut out = String::new();
        for (name, user) in &self.users {
            out += &format!(
                "user:{}:{}:{}:{}:{}\n",
                name, user.uid, user.gid, user.home, user.shell
            );
        }
        for (name, group) in &self.groups {
            let members: Vec<&str> = group.members.iter().map(String::as_str).collect();
            out += &format!("group:{}:{}:{}\n", name, group.gid, members.join(","));
        }
        out.into_bytes()
    }

    pub fn users(&self) -> impl Iterator<Item = (&str, &User)> {
        self.users.iter().map(|(name, user)| (name.as_str(), user))
    }

    pub fn groups(&self) -> impl Iterator<Item = (&str, &Group)> {
        self.groups
            .iter()
            .map(|(name, group)| (name.as_str(), group))
    }

    pub fn user(&self, name: &str) -> Option<&User> {
        self.users.get(name)
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.get(name)
    }

    pub fn group_name(&self, gid: u32) -> Option<&str> {
        self.groups()
            .find(|(_, group)| group.gid == gid)
            .map(|(name, _)| name)
    }

    pub fn groups_of(&self, user: &str) -> Vec<u32> {
        self.groups
            .values()
            .filter(|group| group.members.contains(user))
            .map(|group| group.gid)
            .collect()
    }

    /// The user also gets a group of the same name, with the same id.
    pub fn add_user(&mut self, name: &str) -> Result<u32> {
        if !valid_name(name) {
            return Err(Error::InvalidName);
        }
        if self.users.contains_key(name) || self.groups.contains_key(name) {
            return Err(Error::Exists);
        }
        let id = self.free_id()?;
        self.groups.insert(
            name.to_string(),
            Group {
                gid: id,
                members: BTreeSet::new(),
            },
        );
        self.users.insert(
            name.to_string(),
            User {
                uid: id,
                gid: id,
                home: format!("/home/{}", name),
                shell: "/bin/sh".to_string(),
            },
        );
        Ok(id)
    }

    pub fn add_group(&mut self, name: &str) -> Result<u32> {
        if !valid_name(name) {
            return Err(Error::InvalidName);
        }
        if self.groups.contains_key(name) {
            return Err(Error::Exists);
        }
        let gid = self.free_id()?;
        self.groups.insert(
            name.to_string(),
            Group {
                gid,
                members: BTreeSet::new(),
            },
        );
        Ok(gid)
    }

    fn free_id(&self) -> Result<u32> {
        let used = |id| {
            self.users.values().any(|user| user.uid == id)
                || self.groups.values().any(|group| group.gid == id)
        };
        (FIRST_ID..u32::MAX)
            .find(|&id| !used(id))
            .ok_or(Error::NoIds)
    }

    /// Also drops the user's own group, unless another user has it as primary group.
    pub fn remove_user(&mut self, name: &str) -> Result<()> {
        let user = self.users.remove(name).ok_or(Error::NotFound)?;
        for group in self.groups.values_mut() {
            group.members.remove(name);
        }
        let own = self
            .groups
            .get(name)
            .is_some_and(|group| group.gid == user.uid);
        if own && !self.users.values().any(|other| other.gid == user.uid) {
            self.groups.remove(name);
        }
        Ok(())
    }

    pub fn remove_group(&mut self, name: &str) -> Result<()> {
        let gid = self.groups.get(name).ok_or(Error::NotFound)?.gid;
        if self.users.values().any(|user| user.gid == gid) {
            return Err(Error::InUse);
        }
        self.groups.remove(name);
        Ok(())
    }

    pub fn set_home(&mut self, name: &str, home: &str) -> Result<()> {
        let user = self.users.get_mut(name).ok_or(Error::NotFound)?;
        user.home = checked_path(home)?;
        Ok(())
    }

    pub fn set_shell(&mut self, name: &str, shell: &str) -> Result<()> {
        let user = self.users.get_mut(name).ok_or(Error::NotFound)?;
        user.shell = checked_path(shell)?;
        Ok(())
    }

    pub fn set_group(&mut self, name: &str, group: &str) -> Result<()> {
        let gid = self.groups.get(group).ok_or(Error::NotFound)?.gid;
        self.users.get_mut(name).ok_or(Error::NotFound)?.gid = gid;
        Ok(())
    }

    pub fn add_member(&mut self, group: &str, user: &str) -> Result<()> {
        if !self.users.contains_key(user) {
            return Err(Error::NotFound);
        }
        let group = self.groups.get_mut(group).ok_or(Error::NotFound)?;
        if !group.members.insert(user.to_string()) {
            return Err(Error::Exists);
        }
        Ok(())
    }

    pub fn remove_member(&mut self, group: &str, user: &str) -> Result<()> {
        let group = self.groups.get_mut(group).ok_or(Error::NotFound)?;
        if !group.members.remove(user) {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/') && !path.contains([':', '\n'])
}

fn checked_path(path: &str) -> Result<String> {
    if valid_path(path) {
        Ok(path.to_string())
    } else {
        Err(Error::InvalidValue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYS: &[u8] = b"user:sys:0:0:/:/bin/sh\ngroup:sys:0:\n";

    #[test]
    fn round_trips_through_text() {
        let mut db = UserDb::parse(SYS).unwrap();
        db.add_user("alice").unwrap();
        db.add_group("wheel").unwrap();
        db.add_member("wheel", "sys").unwrap();
        db.add_member("wheel", "alice").unwrap();
        assert_eq!(db.groups_of("alice"), [1001]);
        db.set_shell("alice", "/bin/other").unwrap();
        assert_eq!(UserDb::parse(&db.serialize()).unwrap(), db);
        assert_eq!(
            db.serialize(),
            b"user:alice:1000:1000:/home/alice:/bin/other\nuser:sys:0:0:/:/bin/sh\n\
              group:alice:1000:\ngroup:sys:0:\ngroup:wheel:1001:alice,sys\n"
        );
    }

    #[test]
    fn users_get_their_own_group() {
        let mut db = UserDb::parse(SYS).unwrap();
        assert_eq!(db.add_user("alice"), Ok(1000));
        assert_eq!(db.add_group("staff"), Ok(1001));
        assert_eq!(db.add_user("bob"), Ok(1002));
        assert_eq!(db.group_name(db.user("bob").unwrap().gid), Some("bob"));
        assert_eq!(db.add_user("bob"), Err(Error::Exists));
        assert_eq!(db.add_user("staff"), Err(Error::Exists));
        assert_eq!(db.add_user("Bob"), Err(Error::InvalidName));
        assert_eq!(db.add_user("a:b"), Err(Error::InvalidName));
    }

    #[test]
    fn removing_a_user_cleans_up() {
        let mut db = UserDb::parse(SYS).unwrap();
        db.add_user("alice").unwrap();
        db.add_member("sys", "alice").unwrap();
        db.remove_user("alice").unwrap();
        assert!(db.group("alice").is_none());
        assert!(db.group("sys").unwrap().members.is_empty());
        assert_eq!(db.add_user("bob"), Ok(1000));
    }

    #[test]
    fn primary_groups_stay() {
        let mut db = UserDb::parse(SYS).unwrap();
        db.add_user("alice").unwrap();
        db.add_user("bob").unwrap();
        db.set_group("bob", "alice").unwrap();
        db.set_group("alice", "sys").unwrap();
        assert_eq!(db.remove_group("alice"), Err(Error::InUse));
        db.remove_user("alice").unwrap();
        assert!(db.group("alice").is_some());
        db.remove_user("bob").unwrap();
        assert!(db.group("bob").is_none());
        assert_eq!(db.set_group("bob", "nobody"), Err(Error::NotFound));
    }

    #[test]
    fn rejects_bad_values() {
        let mut db = UserDb::parse(SYS).unwrap();
        assert_eq!(db.set_home("sys", "relative"), Err(Error::InvalidValue));
        assert_eq!(db.set_home("sys", "/a:b"), Err(Error::InvalidValue));
        assert_eq!(db.add_member("sys", "ghost"), Err(Error::NotFound));
    }

    #[test]
    fn rejects_malformed_text() {
        for text in [
            &b"user:sys:0:0:/\n"[..],
            b"user:sys:x:0:/:/bin/sh\ngroup:sys:0:\n",
            b"user:sys:0:5:/:/bin/sh\ngroup:sys:0:\n",
            b"user:sys:0:0:/:/bin/sh\nuser:sys:1:0:/:/bin/sh\ngroup:sys:0:\n",
            b"group:a:1:\ngroup:b:1:\n",
            b"group:a:1:Bad\n",
            b"other:a\n",
        ] {
            assert_eq!(UserDb::parse(text), Err(Error::Malformed));
        }
    }
}
