use alloc::{collections::BTreeMap, string::String, sync::Arc, vec, vec::Vec};
use fsp::AttachSpec;

use crate::{Located, Node, Path, vfs::InstanceId};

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

/// One provider mount. Namespaces cloned from each other share it, and so its instance.
#[derive(Debug)]
pub struct ProviderAttach {
    pub(crate) spec: AttachSpec,
    pub(crate) instance: spin::Once<InstanceId>,
}

/// Mounts are equal only if they are the same mount.
impl PartialEq for ProviderAttach {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self, other)
    }
}

impl Eq for ProviderAttach {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NsSource {
    Node(Node),
    Provider(Arc<ProviderAttach>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleSource {
    Node(Path),
    Provider(String, String),
}

impl core::fmt::Display for RuleSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            RuleSource::Node(path) => write!(f, "{path}"),
            RuleSource::Provider(provider, args) if args.is_empty() => {
                write!(f, "//:{provider}")
            }
            RuleSource::Provider(provider, args) => write!(f, "//:{provider}/{args}"),
        }
    }
}

/// A rule as it was given, for display; `source` is `None` for `Void`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub ordering: NsOrdering,
    pub target: Path,
    pub source: Option<RuleSource>,
    key: Node,
    applied: Option<NsSource>,
}

fn apply(registry: &mut BTreeMap<Node, Vec<NsSource>>, rule: &Rule) {
    let entries = registry
        .entry(rule.key)
        .or_insert_with(|| vec![NsSource::Node(rule.key)]);
    match (rule.ordering, rule.applied.clone()) {
        (NsOrdering::Void, _) => entries.clear(),
        (NsOrdering::Replace, Some(source)) => *entries = vec![source],
        (NsOrdering::After, Some(source)) => entries.push(source),
        (NsOrdering::Before, Some(source)) => entries.insert(0, source),
        (_, None) => {}
    }
}

#[derive(Debug, Clone, Default)]
pub struct Namespace {
    registry: BTreeMap<Node, Vec<NsSource>>,
    rules: Vec<Rule>,
}

impl Namespace {
    pub fn new() -> Self {
        Self::default()
    }

    /// `target` comes from `locate_target_in`; `source` is ignored for `Void`.
    pub fn insert_path(&mut self, target: &Located, source: &Located, ordering: NsOrdering) {
        let shown = RuleSource::Node(source.path.clone());
        self.insert(target, NsSource::Node(source.node), shown, ordering);
    }

    /// Like `insert_path`, with a provider that is started on first lookup.
    pub fn insert_provider(&mut self, target: &Located, spec: AttachSpec, ordering: NsOrdering) {
        let shown = RuleSource::Provider(spec.provider.clone(), spec.args.clone());
        let mount = ProviderAttach {
            spec,
            instance: spin::Once::new(),
        };
        self.insert(target, NsSource::Provider(Arc::new(mount)), shown, ordering);
    }

    pub fn insert(
        &mut self,
        target: &Located,
        source: NsSource,
        shown: RuleSource,
        ordering: NsOrdering,
    ) {
        let keep = ordering != NsOrdering::Void;
        let rule = Rule {
            ordering,
            target: target.path.clone(),
            source: keep.then_some(shown),
            key: target.node,
            applied: keep.then_some(source),
        };
        apply(&mut self.registry, &rule);
        self.rules.push(rule);
    }

    /// Removes the rules on `target`, or only the newest one with `source`.
    /// Returns whether anything was removed.
    pub fn detach(&mut self, target: &Path, source: Option<&RuleSource>) -> bool {
        let before = self.rules.len();
        match source {
            None => self.rules.retain(|rule| rule.target != *target),
            Some(source) => {
                let newest = self.rules.iter().rposition(|rule| {
                    rule.target == *target && rule.source.as_ref() == Some(source)
                });
                if let Some(index) = newest {
                    self.rules.remove(index);
                }
            }
        }
        if self.rules.len() == before {
            return false;
        }

        self.registry.clear();
        for rule in &self.rules {
            apply(&mut self.registry, rule);
        }
        true
    }

    /// Every rule applied so far, oldest first.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The sources shown in place of `node`, or `None` if no rule covers it.
    pub fn sources(&self, node: &Node) -> Option<&[NsSource]> {
        self.registry.get(node).map(Vec::as_slice)
    }

    pub fn is_voided(&self, node: &Node) -> bool {
        self.sources(node).is_some_and(|sources| sources.is_empty())
    }
}
