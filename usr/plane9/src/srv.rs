//! Serving a provider type from user space, through the channel `sys::deffsp` returns.
//!
//! Each method gets the instance its attachment was given by `attach`.

pub use fsp_server::{
    AttachSpec, Channel, DirEntry, FileSystemError, MAX_MESSAGE, Metadata, NodeData, NodeId,
    NodeKind, Op, Owner, POLL_IN, POLL_OUT, Permissions, PermissionsBits, Request, Result, Server,
    StatChanges,
};

use crate::fs::File;

impl Channel for &File {
    type Error = crate::error::Error;

    fn receive(&mut self, buf: &mut [u8]) -> crate::error::Result<usize> {
        self.read(buf)
    }

    fn send(&mut self, reply: &[u8]) -> crate::error::Result<()> {
        self.write(reply)?;
        Ok(())
    }
}

/// Answers requests until the channel fails.
pub fn serve<S: Server>(mut channel: &File, server: &mut S) -> crate::error::Result<()> {
    fsp_server::serve(&mut channel, server)
}

/// Answers the next request, waiting for it; `sys::poll` on the channel says when there is
/// one. `buf` must hold `MAX_MESSAGE` bytes.
pub fn serve_one<S: Server>(
    mut channel: &File,
    server: &mut S,
    buf: &mut [u8],
) -> crate::error::Result<()> {
    fsp_server::serve_one(&mut channel, server, buf)
}

/// Replies to a request that `Server::defer` kept.
pub fn answer<S: Server>(
    mut channel: &File,
    server: &mut S,
    request: Request,
) -> crate::error::Result<()> {
    fsp_server::answer(&mut channel, server, request)
}
