use crate::fs::NodeId;

const SLOT_BITS: u32 = 32;

/// What a `NodeId` of this provider refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DevNode {
    /// `/dev` itself.
    Root,
    /// `/dev/<name>` a file or a directory, depending on the device.
    Device(u32),
    /// `/dev/<name>/<file>`
    File(u32, u32),
}

impl DevNode {
    pub(super) fn decode(node: NodeId) -> Self {
        let device = (node.0 >> SLOT_BITS) as u32;
        let slot = node.0 as u32; // truncates to the low half

        match (device, slot) {
            (0, 0) => Self::Root,
            (device, 0) => Self::Device(device),
            (device, slot) => Self::File(device, slot - 1),
        }
    }

    pub(super) fn encode(self) -> NodeId {
        let (device, slot) = match self {
            Self::Root => (0, 0),
            Self::Device(device) => (device, 0),
            Self::File(device, index) => (device, index + 1),
        };
        NodeId(u64::from(device) << SLOT_BITS | u64::from(slot))
    }
}
