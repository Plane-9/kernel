// SPDX-License-Identifier: MPL-2.0

//! Providers served from user space: calls go as `fsproto` messages through a channel
//! whose other end is a file the server reads requests from and writes replies to.

use core::sync::atomic::{AtomicU64, Ordering};

use abi::poll_events as events;
use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    sync::Arc,
    vec::Vec,
};
use fsp::{
    Attaching, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, NodeId, Owner,
    POLL_IN, POLL_OUT, Permissions, ProviderType, Result, StatChanges,
};
use fsproto::{Answer, Kind, MAX_DATA, Op, Reply, Request};
use x86_64::instructions::interrupts::without_interrupts;

use crate::{
    fs::{self, poll},
    task::WaitQueue,
};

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
    /// Instance of each cancelled open, to close the node if its reply arrives late.
    cancelled_opens: BTreeMap<u64, u64>,
    closed: bool,
}

impl Channel {
    fn call(&self, instance: u64, op: Op) -> Result<Answer> {
        let kind = op.kind();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = Request { id, instance, op }.encode();
        // The lock is also taken with interrupts off, so never preempt its holder.
        without_interrupts(|| {
            let mut state = self.state.lock();
            if state.closed {
                return Err(FileSystemError::IoError);
            }
            state.queue.push_back(msg);
            state.waiting.insert(id, None);
            Ok(())
        })?;
        self.requests.wake_all();
        poll::notify();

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
        let msg = match msg {
            Ok(msg) => msg?,
            Err(_) => self.cancel(id, instance, kind)?,
        };
        let reply = Reply::decode(&msg)?;
        if reply.kind != kind {
            return Err(FileSystemError::InvalidData);
        }
        reply.result
    }

    /// Cancels call `id`, or returns its reply if it already arrived.
    fn cancel(&self, id: u64, instance: u64, kind: Kind) -> Result<Vec<u8>> {
        let reply = without_interrupts(|| {
            let mut state = self.state.lock();
            if let Some(reply) = state.waiting.remove(&id).flatten() {
                return Some(reply);
            }
            let unsent = state
                .queue
                .iter()
                .position(|msg| fsproto::message_id(msg) == Some(id));
            if let Some(index) = unsent {
                state.queue.remove(index);
            } else if !state.closed {
                if kind == Kind::Open {
                    state.cancelled_opens.insert(id, instance);
                }
                self.push(&mut state, instance, Op::Cancel { id });
            }
            None
        });
        self.requests.wake_all();
        poll::notify();
        reply.ok_or(FileSystemError::Interrupted)
    }

    /// Queues a request that gets no reply.
    fn push(&self, state: &mut State, instance: u64, op: Op) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        state.queue.push_back(Request { id, instance, op }.encode());
    }

    /// Sends a request that gets no reply, without waiting for the server.
    fn send(&self, instance: u64, op: Op) -> Result<()> {
        without_interrupts(|| {
            let mut state = self.state.lock();
            if state.closed {
                return Err(FileSystemError::IoError);
            }
            self.push(&mut state, instance, op);
            Ok(())
        })?;
        self.requests.wake_all();
        poll::notify();
        Ok(())
    }

    /// Waits for the next request. Fails with `InvalidArgument` if it is longer than `max`.
    fn receive(&self, max: usize) -> Result<Vec<u8>> {
        self.requests.wait_until(|| {
            let mut state = self.state.lock();
            if state.queue.front()?.len() > max {
                return Some(Err(FileSystemError::InvalidArgument));
            }
            state.queue.pop_front().map(Ok)
        })?
    }

    /// Replies to calls no longer waiting are dropped.
    fn answer(&self, msg: &[u8]) -> Result<usize> {
        let id = fsproto::message_id(msg).ok_or(FileSystemError::InvalidArgument)?;
        let reply = msg.to_vec();
        let late_open = without_interrupts(|| {
            let mut state = self.state.lock();
            if let Some(slot @ None) = state.waiting.get_mut(&id) {
                *slot = Some(reply);
                return None;
            }
            state.cancelled_opens.remove(&id)
        });
        if let Some(instance) = late_open
            && let Ok(Reply {
                result: Ok(Answer::Node(node)),
                ..
            }) = Reply::decode(msg)
        {
            let _ = self.send(instance, Op::Close { node });
        }
        self.replies.wake_all();
        Ok(msg.len())
    }

    fn close(&self) {
        without_interrupts(|| {
            let mut state = self.state.lock();
            state.closed = true;
            state.queue.clear();
            state.cancelled_opens.clear();
        });
        self.requests.wake_all();
        self.replies.wake_all();
        poll::notify();
    }
}

/// The server's end. Dropping it stops the provider: its nodes become stale.
pub struct Endpoint {
    name: String,
    channel: Arc<Channel>,
}

impl Endpoint {
    /// Readable once a request waits; replies never block.
    pub fn poll(&self) -> i16 {
        let waiting = without_interrupts(|| !self.channel.state.lock().queue.is_empty());
        events::OUT | if waiting { events::IN } else { 0 }
    }

    /// Returns the next request. Fails with `InvalidArgument` if it is longer than `max`.
    pub fn receive(&self, max: usize) -> Result<Vec<u8>> {
        self.channel.receive(max)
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
            cancelled_opens: BTreeMap::new(),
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

    fn open(&self, node: NodeId, flags: u32) -> Result<NodeId> {
        let owner = fs::owner();
        self.node(Op::Open { node, flags, owner })
    }

    fn close(&self, node: NodeId) -> Result<()> {
        self.channel.send(self.instance, Op::Close { node })
    }

    /// A server that does not answer `Poll` is taken to be always ready.
    fn poll(&self, node: NodeId) -> Result<u32> {
        match self.call(Op::Poll { node }) {
            Ok(Answer::Events(events)) => Ok(events),
            Err(FileSystemError::Interrupted) => Err(FileSystemError::Interrupted),
            _ => Ok(POLL_IN | POLL_OUT),
        }
    }

    fn poll_period(&self) -> u64 {
        10
    }

    fn detach(&self) -> Result<()> {
        self.done(Op::Detach)
    }
}
