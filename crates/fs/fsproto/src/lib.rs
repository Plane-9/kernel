// SPDX-License-Identifier: MPL-2.0

//! The messages between the kernel and a provider served from user space.
//!
//! Every integer is little-endian. A request is
//! `[size: u32][id: u64][kind: u8][instance: u64][args]` and its reply is
//! `[size: u32][id: u64][kind: u8][error: u8][answer]`, where `size` counts the whole
//! message, `kind` is the request's and the answer is only there when `error` is 0.
//! Strings and data are a `u32` length and the bytes.

#![no_std]
extern crate alloc;

use alloc::{string::String, vec::Vec};
use fsp::{
    AttachSpec, DirEntry, FileSystemError, Metadata, NodeData, NodeId, NodeKind, Owner,
    Permissions, StatChanges,
};

/// The most bytes one read or write carries.
pub const MAX_DATA: usize = 64 * 1024;
pub const MAX_MESSAGE: usize = MAX_DATA + 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Attach = 1,
    Root,
    Walk,
    Stat,
    Read,
    ReadDir,
    Write,
    Create,
    Remove,
    SetStat,
    Rename,
    Detach,
    Poll,
}

impl Kind {
    fn from_u8(byte: u8) -> Option<Kind> {
        use Kind::*;
        [
            Attach, Root, Walk, Stat, Read, ReadDir, Write, Create, Remove, SetStat, Rename,
            Detach, Poll,
        ]
        .into_iter()
        .find(|kind| *kind as u8 == byte)
    }
}

/// `instance` is the one `Attach` answered; an `Attach` sends 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub instance: u64,
    pub op: Op,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Attach {
        args: String,
    },
    Root,
    Walk {
        node: NodeId,
        name: String,
    },
    Stat {
        node: NodeId,
    },
    Read {
        node: NodeId,
        offset: u64,
        count: u32,
    },
    ReadDir {
        node: NodeId,
        cursor: u64,
    },
    Write {
        node: NodeId,
        offset: u64,
        data: Vec<u8>,
    },
    Create {
        parent: NodeId,
        name: String,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    },
    Remove {
        parent: NodeId,
        name: String,
    },
    SetStat {
        node: NodeId,
        changes: StatChanges,
    },
    Rename {
        old_parent: NodeId,
        old_name: String,
        new_parent: NodeId,
        new_name: String,
    },
    Detach,
    Poll {
        node: NodeId,
    },
}

impl Op {
    pub fn kind(&self) -> Kind {
        match self {
            Op::Attach { .. } => Kind::Attach,
            Op::Root => Kind::Root,
            Op::Walk { .. } => Kind::Walk,
            Op::Stat { .. } => Kind::Stat,
            Op::Read { .. } => Kind::Read,
            Op::ReadDir { .. } => Kind::ReadDir,
            Op::Write { .. } => Kind::Write,
            Op::Create { .. } => Kind::Create,
            Op::Remove { .. } => Kind::Remove,
            Op::SetStat { .. } => Kind::SetStat,
            Op::Rename { .. } => Kind::Rename,
            Op::Detach => Kind::Detach,
            Op::Poll { .. } => Kind::Poll,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub id: u64,
    pub kind: Kind,
    pub result: Result<Answer, FileSystemError>,
}

/// What each kind answers: `Attach` an instance, `Root`, `Walk` and `Create` a node,
/// `Stat` metadata, `Read` data, `ReadDir` entries, `Write` a count, `Poll` events, the rest
/// `Done`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Instance(u64),
    Node(NodeId),
    Stat(Metadata),
    Data(Vec<u8>),
    Entries {
        entries: Vec<DirEntry>,
        next: Option<u64>,
    },
    Written(u32),
    Done,
    Events(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

impl From<Malformed> for FileSystemError {
    fn from(_: Malformed) -> Self {
        FileSystemError::InvalidData
    }
}

type Decoded<T> = Result<T, Malformed>;

const ERRORS: [FileSystemError; 23] = {
    use FileSystemError::*;
    [
        NotFound,
        AlreadyExists,
        InvalidPath,
        PermissionDenied,
        IoError,
        UnknownError,
        Unsupported,
        NotADirectory,
        IsADirectory,
        NotEmpty,
        Stale,
        UnknownProvider,
        TooManyRedirects,
        WouldBlock,
        InvalidArgument,
        UnexpectedEof,
        WriteZero,
        NoSpace,
        InvalidData,
        BrokenPipe,
        CrossFsp,
        OutOfBounds,
        Interrupted,
    ]
};

fn error_code(err: FileSystemError) -> u8 {
    ERRORS
        .iter()
        .position(|e| *e == err)
        .map_or(6, |i| i as u8 + 1)
}

fn error_from(code: u8) -> FileSystemError {
    ERRORS
        .get(code as usize - 1)
        .copied()
        .unwrap_or(FileSystemError::UnknownError)
}

/// The id of a whole message, if `msg` is one.
pub fn message_id(msg: &[u8]) -> Option<u64> {
    let size = u32::from_le_bytes(msg.get(..4)?.try_into().ok()?) as usize;
    (size == msg.len() && size >= 13).then(|| u64::from_le_bytes(msg[4..12].try_into().unwrap()))
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new(self.id, self.op.kind());
        w.u64(self.instance);
        match &self.op {
            Op::Attach { args } => w.str(args),
            Op::Root | Op::Detach => {}
            Op::Walk { node, name } | Op::Remove { parent: node, name } => {
                w.u64(node.0);
                w.str(name);
            }
            Op::Stat { node } | Op::Poll { node } => w.u64(node.0),
            Op::Read {
                node,
                offset,
                count,
            } => {
                w.u64(node.0);
                w.u64(*offset);
                w.u32(*count);
            }
            Op::ReadDir { node, cursor } => {
                w.u64(node.0);
                w.u64(*cursor);
            }
            Op::Write { node, offset, data } => {
                w.u64(node.0);
                w.u64(*offset);
                w.bytes(data);
            }
            Op::Create {
                parent,
                name,
                data,
                perms,
                owner,
            } => {
                w.u64(parent.0);
                w.str(name);
                w.node_data(data);
                w.u16(perms.to_bits());
                w.owner(*owner);
            }
            Op::SetStat { node, changes } => {
                w.u64(node.0);
                w.changes(changes);
            }
            Op::Rename {
                old_parent,
                old_name,
                new_parent,
                new_name,
            } => {
                w.u64(old_parent.0);
                w.str(old_name);
                w.u64(new_parent.0);
                w.str(new_name);
            }
        }
        w.finish()
    }

    pub fn decode(msg: &[u8]) -> Decoded<Request> {
        let (id, kind, mut r) = Reader::open(msg)?;
        let instance = r.u64()?;
        let node = |r: &mut Reader| r.u64().map(NodeId);
        let op = match kind {
            Kind::Attach => Op::Attach { args: r.str()? },
            Kind::Root => Op::Root,
            Kind::Walk => Op::Walk {
                node: node(&mut r)?,
                name: r.str()?,
            },
            Kind::Stat => Op::Stat {
                node: node(&mut r)?,
            },
            Kind::Read => Op::Read {
                node: node(&mut r)?,
                offset: r.u64()?,
                count: r.u32()?,
            },
            Kind::ReadDir => Op::ReadDir {
                node: node(&mut r)?,
                cursor: r.u64()?,
            },
            Kind::Write => Op::Write {
                node: node(&mut r)?,
                offset: r.u64()?,
                data: r.bytes()?,
            },
            Kind::Create => Op::Create {
                parent: node(&mut r)?,
                name: r.str()?,
                data: r.node_data()?,
                perms: Permissions::from_octal(r.u16()?),
                owner: r.owner()?,
            },
            Kind::Remove => Op::Remove {
                parent: node(&mut r)?,
                name: r.str()?,
            },
            Kind::SetStat => Op::SetStat {
                node: node(&mut r)?,
                changes: r.changes()?,
            },
            Kind::Rename => Op::Rename {
                old_parent: node(&mut r)?,
                old_name: r.str()?,
                new_parent: node(&mut r)?,
                new_name: r.str()?,
            },
            Kind::Detach => Op::Detach,
            Kind::Poll => Op::Poll {
                node: node(&mut r)?,
            },
        };
        r.end()?;
        Ok(Request { id, instance, op })
    }
}

impl Reply {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new(self.id, self.kind);
        let answer = match &self.result {
            Ok(answer) => {
                w.u8(0);
                answer
            }
            Err(err) => {
                w.u8(error_code(*err));
                return w.finish();
            }
        };
        match answer {
            Answer::Instance(id) => w.u64(*id),
            Answer::Node(node) => w.u64(node.0),
            Answer::Stat(meta) => w.metadata(meta),
            Answer::Data(data) => w.bytes(data),
            Answer::Entries { entries, next } => {
                w.u32(entries.len() as u32);
                for entry in entries {
                    w.u64(entry.node.0);
                    w.u8(node_kind_code(entry.kind));
                    w.str(&entry.name);
                }
                w.opt(*next);
            }
            Answer::Written(n) | Answer::Events(n) => w.u32(*n),
            Answer::Done => {}
        }
        w.finish()
    }

    pub fn decode(msg: &[u8]) -> Decoded<Reply> {
        let (id, kind, mut r) = Reader::open(msg)?;
        let code = r.u8()?;
        if code != 0 {
            r.end()?;
            return Ok(Reply {
                id,
                kind,
                result: Err(error_from(code)),
            });
        }
        let answer = match kind {
            Kind::Attach => Answer::Instance(r.u64()?),
            Kind::Root | Kind::Walk | Kind::Create => Answer::Node(NodeId(r.u64()?)),
            Kind::Stat => Answer::Stat(r.metadata()?),
            Kind::Read => Answer::Data(r.bytes()?),
            Kind::ReadDir => {
                let count = r.u32()? as usize;
                let mut entries = Vec::new();
                for _ in 0..count {
                    entries.push(DirEntry {
                        node: NodeId(r.u64()?),
                        kind: node_kind_from(r.u8()?)?,
                        name: r.str()?,
                    });
                }
                Answer::Entries {
                    entries,
                    next: r.opt()?,
                }
            }
            Kind::Write => Answer::Written(r.u32()?),
            Kind::Poll => Answer::Events(r.u32()?),
            Kind::Remove | Kind::SetStat | Kind::Rename | Kind::Detach => Answer::Done,
        };
        r.end()?;
        Ok(Reply {
            id,
            kind,
            result: Ok(answer),
        })
    }
}

fn node_kind_code(kind: NodeKind) -> u8 {
    match kind {
        NodeKind::File => 0,
        NodeKind::Directory => 1,
        NodeKind::Symlink => 2,
        NodeKind::Attachment => 3,
    }
}

fn node_kind_from(code: u8) -> Decoded<NodeKind> {
    Ok(match code {
        0 => NodeKind::File,
        1 => NodeKind::Directory,
        2 => NodeKind::Symlink,
        3 => NodeKind::Attachment,
        _ => return Err(Malformed),
    })
}

struct Writer(Vec<u8>);

impl Writer {
    fn new(id: u64, kind: Kind) -> Self {
        let mut w = Writer(Vec::new());
        w.u32(0);
        w.u64(id);
        w.u8(kind as u8);
        w
    }

    fn finish(mut self) -> Vec<u8> {
        let size = self.0.len() as u32;
        self.0[..4].copy_from_slice(&size.to_le_bytes());
        self.0
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn opt(&mut self, v: Option<u64>) {
        self.u8(v.is_some() as u8);
        self.u64(v.unwrap_or(0));
    }

    fn bytes(&mut self, v: &[u8]) {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v);
    }

    fn str(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }

    fn owner(&mut self, owner: Owner) {
        self.u32(owner.uid);
        self.u32(owner.gid);
    }

    fn node_data(&mut self, data: &NodeData) {
        match data {
            NodeData::File { size } => {
                self.u8(0);
                self.opt(*size);
            }
            NodeData::Directory => self.u8(1),
            NodeData::Symlink { target } => {
                self.u8(2);
                self.str(target);
            }
            NodeData::Attachment(spec) => {
                self.u8(3);
                self.str(&spec.provider);
                self.str(&spec.args);
            }
        }
    }

    fn metadata(&mut self, meta: &Metadata) {
        self.node_data(&meta.kind);
        self.u16(meta.perms.to_bits());
        self.owner(meta.owner);
        self.opt(meta.modified);
        self.u64(meta.generation);
    }

    fn changes(&mut self, changes: &StatChanges) {
        let mask = changes.perms.is_some() as u8
            | (changes.size.is_some() as u8) << 1
            | (changes.modified.is_some() as u8) << 2
            | (changes.name.is_some() as u8) << 3
            | (changes.uid.is_some() as u8) << 4
            | (changes.gid.is_some() as u8) << 5;
        self.u8(mask);
        if let Some(perms) = changes.perms {
            self.u16(perms.to_bits());
        }
        if let Some(uid) = changes.uid {
            self.u32(uid);
        }
        if let Some(gid) = changes.gid {
            self.u32(gid);
        }
        if let Some(size) = changes.size {
            self.u64(size);
        }
        if let Some(modified) = changes.modified {
            self.u64(modified);
        }
        if let Some(name) = &changes.name {
            self.str(name);
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn open(msg: &'a [u8]) -> Decoded<(u64, Kind, Self)> {
        let id = message_id(msg).ok_or(Malformed)?;
        let kind = Kind::from_u8(msg[12]).ok_or(Malformed)?;
        Ok((id, kind, Reader(&msg[13..])))
    }

    fn end(&self) -> Decoded<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Malformed)
        }
    }

    fn take(&mut self, n: usize) -> Decoded<&'a [u8]> {
        if self.0.len() < n {
            return Err(Malformed);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Decoded<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Decoded<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Decoded<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Decoded<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn opt(&mut self) -> Decoded<Option<u64>> {
        let present = self.u8()?;
        let v = self.u64()?;
        match present {
            0 => Ok(None),
            1 => Ok(Some(v)),
            _ => Err(Malformed),
        }
    }

    fn bytes(&mut self) -> Decoded<Vec<u8>> {
        let len = self.u32()? as usize;
        Ok(self.take(len)?.to_vec())
    }

    fn str(&mut self) -> Decoded<String> {
        String::from_utf8(self.bytes()?).map_err(|_| Malformed)
    }

    fn owner(&mut self) -> Decoded<Owner> {
        Ok(Owner {
            uid: self.u32()?,
            gid: self.u32()?,
        })
    }

    fn node_data(&mut self) -> Decoded<NodeData> {
        Ok(match self.u8()? {
            0 => NodeData::File { size: self.opt()? },
            1 => NodeData::Directory,
            2 => NodeData::Symlink {
                target: self.str()?,
            },
            3 => NodeData::Attachment(AttachSpec {
                provider: self.str()?,
                args: self.str()?,
            }),
            _ => return Err(Malformed),
        })
    }

    fn metadata(&mut self) -> Decoded<Metadata> {
        Ok(Metadata {
            kind: self.node_data()?,
            perms: Permissions::from_octal(self.u16()?),
            owner: self.owner()?,
            modified: self.opt()?,
            generation: self.u64()?,
        })
    }

    fn changes(&mut self) -> Decoded<StatChanges> {
        let mask = self.u8()?;
        if mask > 0b11_1111 {
            return Err(Malformed);
        }
        let has = |bit: u8| mask & bit != 0;
        Ok(StatChanges {
            perms: if has(1) {
                Some(Permissions::from_octal(self.u16()?))
            } else {
                None
            },
            uid: if has(16) { Some(self.u32()?) } else { None },
            gid: if has(32) { Some(self.u32()?) } else { None },
            size: if has(2) { Some(self.u64()?) } else { None },
            modified: if has(4) { Some(self.u64()?) } else { None },
            name: if has(8) { Some(self.str()?) } else { None },
        })
    }
}

#[cfg(test)]
mod tests {
    use alloc::{string::ToString, vec};

    use super::*;

    fn request(op: Op) {
        let req = Request {
            id: 7,
            instance: 3,
            op,
        };
        assert_eq!(Request::decode(&req.encode()), Ok(req));
    }

    fn reply(kind: Kind, result: Result<Answer, FileSystemError>) {
        let reply = Reply {
            id: 9,
            kind,
            result,
        };
        assert_eq!(Reply::decode(&reply.encode()), Ok(reply));
    }

    #[test]
    fn requests_survive_the_trip() {
        request(Op::Attach {
            args: "a/b".to_string(),
        });
        request(Op::Root);
        request(Op::Poll { node: NodeId(4) });
        request(Op::Read {
            node: NodeId(4),
            offset: 10,
            count: 512,
        });
        request(Op::Write {
            node: NodeId(4),
            offset: 0,
            data: vec![1, 2, 3],
        });
        request(Op::Create {
            parent: NodeId(1),
            name: "link".to_string(),
            data: NodeData::Attachment(AttachSpec {
                provider: "ramfs".to_string(),
                args: "x".to_string(),
            }),
            perms: Permissions::from_octal(0o751),
            owner: Owner { uid: 1000, gid: 10 },
        });
        request(Op::SetStat {
            node: NodeId(2),
            changes: StatChanges {
                size: Some(0),
                gid: Some(10),
                name: Some("n".to_string()),
                ..Default::default()
            },
        });
        request(Op::Rename {
            old_parent: NodeId(1),
            old_name: "a".to_string(),
            new_parent: NodeId(2),
            new_name: "b".to_string(),
        });
    }

    #[test]
    fn replies_survive_the_trip() {
        reply(Kind::Attach, Ok(Answer::Instance(5)));
        reply(
            Kind::Stat,
            Ok(Answer::Stat(Metadata {
                kind: NodeData::File { size: None },
                perms: Permissions::from_octal(0o644),
                owner: Owner { uid: 1, gid: 2 },
                modified: Some(99),
                generation: 3,
            })),
        );
        reply(
            Kind::ReadDir,
            Ok(Answer::Entries {
                entries: vec![DirEntry {
                    name: "f".to_string(),
                    node: NodeId(8),
                    kind: NodeKind::Symlink,
                }],
                next: Some(1),
            }),
        );
        reply(Kind::Remove, Ok(Answer::Done));
        reply(Kind::Poll, Ok(Answer::Events(5)));
        for err in ERRORS {
            reply(Kind::Walk, Err(err));
        }
    }

    #[test]
    fn broken_messages_are_refused() {
        let msg = Request {
            id: 1,
            instance: 0,
            op: Op::Stat { node: NodeId(1) },
        }
        .encode();
        assert_eq!(Request::decode(&msg[..msg.len() - 1]), Err(Malformed));
        let mut longer = msg.clone();
        longer.push(0);
        longer[0] += 1;
        assert_eq!(Request::decode(&longer), Err(Malformed));
        assert_eq!(message_id(&msg), Some(1));
    }
}
