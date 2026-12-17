use alloc::string::ToString;
use fsp::{AttachSpec, FileSystemError};
use vfs::{NsOrdering, RuleSource};

use crate::{fs, task};

use super::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttachKind {
    Replace,
    After,
    Before,
    Void,
}

impl TryFrom<&str> for AttachKind {
    type Error = FileSystemError;

    fn try_from(value: &str) -> core::result::Result<Self, Self::Error> {
        match value {
            "R" | "r" | "replace" => Ok(Self::Replace),
            "A" | "a" | "after" => Ok(Self::After),
            "B" | "b" | "before" => Ok(Self::Before),
            "V" | "v" | "void" => Ok(Self::Void),
            _ => Err(FileSystemError::InvalidArgument),
        }
    }
}

impl From<AttachKind> for NsOrdering {
    fn from(value: AttachKind) -> Self {
        match value {
            AttachKind::Replace => NsOrdering::Replace,
            AttachKind::After => NsOrdering::After,
            AttachKind::Before => NsOrdering::Before,
            AttachKind::Void => NsOrdering::Void,
        }
    }
}

/// `<kind> <target> <source>`, or `void <target>`.
pub fn attach(pid: u64, args: &[&str]) -> Result<()> {
    let (kind, target, source) = match *args {
        [kind, target] => (AttachKind::try_from(kind)?, target, None),
        [kind, target, source] => (AttachKind::try_from(kind)?, target, Some(source)),
        _ => return Err(FileSystemError::InvalidArgument),
    };
    // Only `void` goes without a source, and it takes none.
    if (kind == AttachKind::Void) != source.is_none() {
        return Err(FileSystemError::InvalidArgument);
    }

    let ns = task::namespace_of(pid).ok_or(FileSystemError::NotFound)?;
    let target = fs::absolute(target).map_err(|_| FileSystemError::InvalidArgument)?;
    let target = fs::locate_target(&ns, &target).map_err(|_| FileSystemError::NotFound)?;
    let ordering = NsOrdering::from(kind);

    match source {
        None => {
            task::update_namespace_of(pid, |ns| {
                // The source is ignored for `Void`.
                ns.insert_path(&target, &target, ordering);
            });
        }
        Some(source) if source.starts_with("//:") => {
            let spec = provider_spec(source).ok_or(FileSystemError::InvalidArgument)?;
            task::update_namespace_of(pid, |ns| {
                ns.insert_provider(&target, spec, ordering);
            });
        }
        Some(source) => {
            let source = fs::absolute(source).map_err(|_| FileSystemError::InvalidArgument)?;
            let source = fs::locate(&source).map_err(|_| FileSystemError::NotFound)?;
            task::update_namespace_of(pid, |ns| {
                ns.insert_path(&target, &source, ordering);
            });
        }
    }

    Ok(())
}

/// `<target> [source]`
pub fn detach(pid: u64, args: &[&str]) -> Result<()> {
    let (target, source) = match *args {
        [target] => (target, None),
        [target, source] => (target, Some(source)),
        _ => return Err(FileSystemError::InvalidArgument),
    };

    let target = fs::absolute(target).map_err(|_| FileSystemError::InvalidArgument)?;
    let source = match source {
        None => None,
        Some(value) if value.starts_with("//:") => {
            let spec = provider_spec(value).ok_or(FileSystemError::InvalidArgument)?;
            Some(RuleSource::Provider(spec.provider, spec.args))
        }
        Some(value) => Some(RuleSource::Node(
            fs::absolute(value).map_err(|_| FileSystemError::InvalidArgument)?,
        )),
    };

    let mut removed = false;
    task::update_namespace_of(pid, |ns| {
        removed = ns.detach(&target, source.as_ref());
    });

    if removed {
        fs::release_unused();
        Ok(())
    } else {
        Err(FileSystemError::NotFound)
    }
}

/// Parses `//:provider[/args]`.
fn provider_spec(value: &str) -> Option<AttachSpec> {
    let rest = value.strip_prefix("//:")?;
    let (provider, args) = rest.split_once("/:").unwrap_or((rest, ""));
    if provider.is_empty() {
        return None;
    }
    Some(AttachSpec {
        provider: provider.to_string(),
        args: args.to_string(),
    })
}
