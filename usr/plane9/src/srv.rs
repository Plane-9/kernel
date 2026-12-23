//! Serving a provider type from user space, through the channel `sys::deffsp` returns.
//!
//! Each method gets the instance its attachment was given by `attach`.

use alloc::{vec, vec::Vec};

pub use fsp::{
    AttachSpec, DirEntry, FileSystemError, Metadata, NodeData, NodeId, NodeKind, Owner, POLL_IN,
    POLL_OUT, Permissions, PermissionsBits, StatChanges,
};
pub use fsproto::MAX_MESSAGE;
use fsproto::{Answer, MAX_DATA, Op, Reply, Request};

use crate::fs::File;

pub type Result<T> = core::result::Result<T, FileSystemError>;

pub trait Server {
    fn attach(&mut self, args: &str) -> Result<u64>;
    fn root(&mut self, instance: u64) -> Result<NodeId>;
    fn walk(&mut self, instance: u64, node: NodeId, name: &str) -> Result<NodeId>;
    fn stat(&mut self, instance: u64, node: NodeId) -> Result<Metadata>;
    fn read(&mut self, instance: u64, node: NodeId, offset: u64, count: usize) -> Result<Vec<u8>>;
    fn read_dir(
        &mut self,
        instance: u64,
        node: NodeId,
        cursor: u64,
        out: &mut Vec<DirEntry>,
    ) -> Result<Option<u64>>;

    fn write(
        &mut self,
        _instance: u64,
        _node: NodeId,
        _offset: u64,
        _data: &[u8],
    ) -> Result<usize> {
        Err(FileSystemError::Unsupported)
    }
    fn create(
        &mut self,
        _instance: u64,
        _parent: NodeId,
        _name: &str,
        _data: NodeData,
        _perms: Permissions,
        _owner: Owner,
    ) -> Result<NodeId> {
        Err(FileSystemError::Unsupported)
    }
    fn remove(&mut self, _instance: u64, _parent: NodeId, _name: &str) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }
    fn set_stat(&mut self, _instance: u64, _node: NodeId, _changes: &StatChanges) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }
    fn rename(
        &mut self,
        _instance: u64,
        _old_parent: NodeId,
        _old_name: &str,
        _new_parent: NodeId,
        _new_name: &str,
    ) -> Result<()> {
        Err(FileSystemError::Unsupported)
    }
    fn detach(&mut self, _instance: u64) -> Result<()> {
        Ok(())
    }
    /// Which of `POLL_IN` and `POLL_OUT` would not block on `node`.
    fn poll(&mut self, _instance: u64, _node: NodeId) -> Result<u32> {
        Ok(POLL_IN | POLL_OUT)
    }
}

/// Answers requests until the channel fails.
pub fn serve<S: Server>(channel: &File, server: &mut S) -> crate::error::Result<()> {
    let mut buf = vec![0u8; MAX_MESSAGE];
    loop {
        serve_one(channel, server, &mut buf)?;
    }
}

/// Answers the next request, waiting for it; `sys::poll` on the channel says when there is
/// one. `buf` must hold `MAX_MESSAGE` bytes.
pub fn serve_one<S: Server>(
    channel: &File,
    server: &mut S,
    buf: &mut [u8],
) -> crate::error::Result<()> {
    let n = channel.read(buf)?;
    let Ok(request) = Request::decode(&buf[..n]) else {
        return Ok(());
    };
    let reply = Reply {
        id: request.id,
        kind: request.op.kind(),
        result: handle(server, request.instance, request.op),
    };
    channel.write(&reply.encode())?;
    Ok(())
}

fn handle<S: Server>(server: &mut S, instance: u64, op: Op) -> Result<Answer> {
    Ok(match op {
        Op::Attach { args } => Answer::Instance(server.attach(&args)?),
        Op::Root => Answer::Node(server.root(instance)?),
        Op::Walk { node, name } => Answer::Node(server.walk(instance, node, &name)?),
        Op::Stat { node } => Answer::Stat(server.stat(instance, node)?),
        Op::Read {
            node,
            offset,
            count,
        } => {
            let count = (count as usize).min(MAX_DATA);
            let mut data = server.read(instance, node, offset, count)?;
            data.truncate(count);
            Answer::Data(data)
        }
        Op::ReadDir { node, cursor } => {
            let mut entries = Vec::new();
            let next = server.read_dir(instance, node, cursor, &mut entries)?;
            Answer::Entries { entries, next }
        }
        Op::Write { node, offset, data } => {
            Answer::Written(server.write(instance, node, offset, &data)? as u32)
        }
        Op::Create {
            parent,
            name,
            data,
            perms,
            owner,
        } => Answer::Node(server.create(instance, parent, &name, data, perms, owner)?),
        Op::Remove { parent, name } => {
            server.remove(instance, parent, &name)?;
            Answer::Done
        }
        Op::SetStat { node, changes } => {
            server.set_stat(instance, node, &changes)?;
            Answer::Done
        }
        Op::Rename {
            old_parent,
            old_name,
            new_parent,
            new_name,
        } => {
            server.rename(instance, old_parent, &old_name, new_parent, &new_name)?;
            Answer::Done
        }
        Op::Detach => {
            server.detach(instance)?;
            Answer::Done
        }
        Op::Poll { node } => Answer::Events(server.poll(instance, node)?),
    })
}
