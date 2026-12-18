// SPDX-License-Identifier: MPL-2.0

//! Providers served from user space: calls go as `fsproto` messages through a channel
//! whose other end is a file the server reads requests from and writes replies to.

use core::sync::atomic::{AtomicU64, Ordering};

use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    sync::Arc,
    vec::Vec,
};
use fsp::{
    Attaching, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId, Owner,
    Permissions, ProviderType, Result, StatChanges,
};
use fsproto::{Answer, MAX_DATA, Op, Reply, Request};

use crate::{fs, task::WaitQueue};

struct Channel {
    state: spin::Mutex<State>,
    next_id: AtomicU64,
    requests: WaitQueue,
    replies: WaitQueue,
}

struct State {
    queue: VecDeque<Vec<u8>>,
    /// Calls still waiting, and their reply once it arrives.
    waiting: BTreeMap<u64, Option<Vec<u8>>>,
    closed: bool,
}

impl Channel {
    fn call(&self, instance: u64, op: Op) -> Result<Answer> {
        let kind = op.kind();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = Request { id, instance, op }.encode();
        {
            let mut state = self.state.lock();
            if state.closed {
                return Err(FileSystemError::IoError);
            }
            state.queue.push_back(msg);
            state.waiting.insert(id, None);
        }
        self.requests.wake_all();

        let msg = self.replies.wait_until(|| {
            let mut state = self.state.lock();
            match state.waiting.get(&id) {
                Some(Some(_)) => state.waiting.remove(&id).flatten().map(Ok),
                _ if state.closed => {
                    state.waiting.remove(&id);
                    Some(Err(FileSystemError::IoError))
                }
                _ => None,
            }
        });
        let Ok(msg) = msg else {
            self.state.lock().waiting.remove(&id);
            return Err(FileSystemError::Interrupted);
        };
        let msg = msg?;
        let reply = Reply::decode(&msg)?;
        if reply.kind != kind {
            return Err(FileSystemError::InvalidData);
        }
        reply.result
    }

    /// Blocks until there is a request; a buffer too small for it is `InvalidArgument`.
    fn receive(&self, buf: &mut [u8]) -> Result<usize> {
        self.requests.wait_until(|| {
            let mut state = self.state.lock();
            let len = state.queue.front()?.len();
            if len > buf.len() {
                return Some(Err(FileSystemError::InvalidArgument));
            }
            let msg = state.queue.pop_front()?;
            buf[..len].copy_from_slice(&msg);
            Some(Ok(len))
        })?
    }

    /// Replies to calls no longer waiting are dropped.
    fn answer(&self, msg: &[u8]) -> Result<usize> {
        let id = fsproto::message_id(msg).ok_or(FileSystemError::InvalidArgument)?;
        let reply = msg.to_vec();
        if let Some(slot @ None) = self.state.lock().waiting.get_mut(&id) {
            *slot = Some(reply);
        }
        self.replies.wake_all();
        Ok(msg.len())
    }

    fn close(&self) {
        {
            let mut state = self.state.lock();
            state.closed = true;
            state.queue.clear();
        }
        self.requests.wake_all();
        self.replies.wake_all();
    }
}

/// The server's end. Dropping it stops the provider: its nodes become stale.
pub struct Endpoint {
    name: String,
    channel: Arc<Channel>,
}

impl Endpoint {
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.channel.receive(buf)
    }

    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        self.channel.answer(buf)
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.channel.close();
        drop(fs::with_vfs(|vfs| vfs.undefine(&self.name)));
    }
}

impl core::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "server {}", self.name)
    }
}

/// Defines the provider type `name`, served through the returned endpoint.
pub fn serve(name: &str) -> Result<Endpoint> {
    if name.is_empty() || name.contains(['/', ':', '\0']) {
        return Err(FileSystemError::InvalidArgument);
    }
    let channel = Arc::new(Channel {
        state: spin::Mutex::new(State {
            queue: VecDeque::new(),
            waiting: BTreeMap::new(),
            closed: false,
        }),
        next_id: AtomicU64::new(0),
        requests: WaitQueue::new(),
        replies: WaitQueue::new(),
    });
    let served = Arc::new(Served(channel.clone()));
    fs::with_vfs(|vfs| vfs.define(name, served))?;
    Ok(Endpoint {
        name: String::from(name),
        channel,
    })
}

struct Served(Arc<Channel>);

impl ProviderType for Served {
    fn attach(&self, args: &str) -> Result<Arc<dyn FileSystemProvider>> {
        let args = String::from(args);
        match self.0.call(0, Op::Attach { args })? {
            Answer::Instance(instance) => Ok(Arc::new(Instance {
                channel: self.0.clone(),
                instance,
            })),
            _ => Err(FileSystemError::InvalidData),
        }
    }
}

struct Instance {
    channel: Arc<Channel>,
    instance: u64,
}

impl Instance {
    fn call(&self, op: Op) -> Result<Answer> {
        self.channel.call(self.instance, op)
    }

    fn node(&self, op: Op) -> Result<NodeId> {
        match self.call(op)? {
            Answer::Node(node) => Ok(node),
            _ => Err(FileSystemError::InvalidData),
        }
    }

    fn done(&self, op: Op) -> Result<()> {
        match self.call(op)? {
            Answer::Done => Ok(()),
            _ => Err(FileSystemError::InvalidData),
        }
    }
}

impl FileSystemProvider for Instance {
    fn attach<A: Attaching>(_: &str, _: A) -> Result<Self> {
        Err(FileSystemError::Unsupported)
    }

    fn root(&self) -> Result<NodeId> {
        self.node(Op::Root)
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        let name = String::from(name);
        self.node(Op::Walk { node, name })
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        match self.call(Op::Stat { node })? {
            Answer::Stat(meta) => Ok(meta),
            _ => Err(FileSystemError::InvalidData),
        }
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let count = buf.len().min(MAX_DATA) as u32;
        match self.call(Op::Read {
            node,
            offset,
            count,
        })? {
            Answer::Data(data) => {
                let n = data.len().min(buf.len());
                buf[..n].copy_from_slice(&data[..n]);
                Ok(n)
            }
            _ => Err(FileSystemError::InvalidData),
        }
    }

    fn read_dir(&self, node: NodeId, cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        match self.call(Op::ReadDir { node, cursor })? {
            Answer::Entries { entries, next } => {
                out.extend(entries);
                Ok(next)
            }
            _ => Err(FileSystemError::InvalidData),
        }
    }

    fn write(&self, node: NodeId, offset: u64, buf: &[u8]) -> Result<usize> {
        let data = buf[..buf.len().min(MAX_DATA)].to_vec();
        let sent = data.len();
        match self.call(Op::Write { node, offset, data })? {
            Answer::Written(n) => Ok((n as usize).min(sent)),
            _ => Err(FileSystemError::InvalidData),
        }
    }

    fn create(
        &self,
        parent: NodeId,
        name: &str,
        data: NodeData,
        perms: Permissions,
        owner: Owner,
    ) -> Result<NodeId> {
        let name = String::from(name);
        self.node(Op::Create {
            parent,
            name,
            data,
            perms,
            owner,
        })
    }

    fn remove(&self, parent: NodeId, name: &str) -> Result<()> {
        let name = String::from(name);
        self.done(Op::Remove { parent, name })
    }

    fn set_stat(&self, node: NodeId, changes: &StatChanges) -> Result<()> {
        let changes = changes.clone();
        self.done(Op::SetStat { node, changes })
    }

    fn rename(
        &self,
        old_parent: NodeId,
        old_name: &str,
        new_parent: NodeId,
        new_name: &str,
    ) -> Result<()> {
        self.done(Op::Rename {
            old_parent,
            old_name: String::from(old_name),
            new_parent,
            new_name: String::from(new_name),
        })
    }

    fn detach(&self) -> Result<()> {
        self.done(Op::Detach)
    }
}
