use alloc::collections::BinaryHeap;
use core::cmp::Reverse;

use crate::Id;

#[derive(Default)]
pub struct Sleepers {
    heap: BinaryHeap<Reverse<(u64, Id)>>,
}

impl Sleepers {
    pub const fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
        }
    }

    pub fn add(&mut self, deadline: u64, id: Id) {
        self.heap.push(Reverse((deadline, id)));
    }

    /// Pops one task whose deadline has passed
    pub fn pop_expired(&mut self, now: u64) -> Option<Id> {
        let &Reverse((deadline, id)) = self.heap.peek()?;
        if deadline > now {
            return None;
        }
        self.heap.pop();
        Some(id)
    }
}
