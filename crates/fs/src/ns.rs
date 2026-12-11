use alloc::{collections::BTreeMap, vec, vec::Vec};

use crate::{Located, Node, Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NsOrdering {
    /// Ordering: D
    Replace,
    /// Ordering: S D
    After,
    /// Ordering: D S
    Before,
    /// Ordering: None
    Void,
}

impl NsOrdering {
    pub fn name(self) -> &'static str {
        match self {
            NsOrdering::Replace => "replace",
            NsOrdering::After => "after",
            NsOrdering::Before => "before",
            NsOrdering::Void => "void",
        }
    }
}

/// A rule as it was given, for display; `source` is `None` for `Void`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub ordering: NsOrdering,
    pub target: Path,
    pub source: Option<Path>,
}

#[derive(Debug, Clone, Default)]
pub struct Namespace {
    registry: BTreeMap<Node, Vec<Node>>,
    rules: Vec<Rule>,
}

impl Namespace {
    pub fn new() -> Self {
        Self {
            registry: BTreeMap::new(),
            rules: Vec::new(),
        }
    }

    /// `target` comes from `locate_target_in`; `source` is ignored for `Void`.
    pub fn insert(&mut self, target: &Located, source: &Located, ordering: NsOrdering) {
        let src = target.node;
        let dst = source.node;
        let entries = self.registry.entry(src).or_insert_with(|| vec![src]);
        match ordering {
            NsOrdering::Replace => *entries = vec![dst],
            NsOrdering::After => entries.push(dst),
            NsOrdering::Before => entries.insert(0, dst),
            NsOrdering::Void => entries.clear(),
        }
        self.rules.push(Rule {
            ordering,
            target: target.path.clone(),
            source: (ordering != NsOrdering::Void).then(|| source.path.clone()),
        });
    }

    /// Every rule applied so far, oldest first.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The nodes to try, in order, when resolution reaches `node`.
    pub fn route<'a>(&'a self, node: &'a Node) -> &'a [Node] {
        self.registry
            .get(node)
            .map_or(core::slice::from_ref(node), Vec::as_slice)
    }
}
