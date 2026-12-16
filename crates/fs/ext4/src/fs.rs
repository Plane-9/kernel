use alloc::{sync::Arc, vec};
use block::BlockDevice;

use crate::{
    bytes::read_bytes, error::{Ext4Error, Result}, superblock::{SUPERBLOCK_OFFSET, SUPERBLOCK_SIZE, Superblock},
};

pub struct Ext4 {
    dev: Arc<dyn BlockDevice>,
    sb: Superblock,
}

impl Ext4 {
    pub fn mount(dev: Arc<dyn BlockDevice>) -> Result<Self> {
        let mut raw = vec![0u8; SUPERBLOCK_SIZE];
        read_bytes(&*dev, SUPERBLOCK_OFFSET, &mut raw)?;
        let sb = Superblock::parse(&raw)?;
        if sb.needs_recovery() {
            return Err(Ext4Error::Unsupported(sb.incompat));
        }
        Ok(Self { dev, sb })
    }

    pub fn superblock(&self) -> &Superblock {
        &self.sb
    }
}
