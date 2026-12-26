//! The Process Provider
//! Attached to /proc: one directory per task, named by its id.

mod attach;

use abi::open_flags;
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use fsp::{AttachSpec, Attaching, Credentials, NodeId, NodeKind, Owner};
use vfs::Path;

use crate::{
    fs::{
        self, DirEntry, FileSystemError, FileSystemProvider, Metadata, NodeData, Permissions,
        Result,
    },
    task::{self, Children, End, KillError, Select, State, TaskInfo},
};

/// Packed into a `NodeId` as `[pid + 1: 32][kind: 8][index: 24]`;
/// pid field 0 holds the nodes outside any process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Root,
    /// `/proc/self`, a symlink to the reader's own directory.
    Myself,
    Proc(u64),
    Ctrl(u64),
    Status(u64),
    FdDir(u64),
    Fd(u64, usize),
    NsDir(u64),
    Rule(u64, usize),
    Cwd(u64),
    Parent(u64),
    WaitDir(u64),
    /// `/proc/<pid>/wait/<child>`: reading it blocks until the child exits.
    Wait(u64, u64),
    /// `/proc/<pid>/wait/{any,g<group>,<child>}[.nohang]`: reading it collects one
    /// matching child as `pid code [note]`, or `0 0` if `.nohang` and they all run.
    WaitFor(u64, Select, bool),
    /// One `fd flags` line per open descriptor, with the flags of `open`.
    FdFlags(u64),
    User(u64),
    /// Writing to it posts a note to the process.
    Note(u64),
    /// Writing to it posts a note to every process in the group.
    NotePg(u64),
}

const PID_SHIFT: u32 = 32;
const KIND_SHIFT: u32 = 24;
const INDEX_MASK: u64 = (1 << KIND_SHIFT) - 1;
/// Within a `WaitFor` index: `[nohang: 1][select: 2][id: 21]`.
const SELECT_SHIFT: u32 = 21;
const NOHANG_SHIFT: u32 = 23;

impl Entry {
    fn pack(self) -> NodeId {
        let (pid, kind, index) = match self {
            Entry::Root => return NodeId(0),
            Entry::Myself => return NodeId(1 << KIND_SHIFT),
            Entry::Proc(pid) => (pid, 0, 0),
            Entry::Ctrl(pid) => (pid, 1, 0),
            Entry::Status(pid) => (pid, 2, 0),
            Entry::FdDir(pid) => (pid, 3, 0),
            Entry::Fd(pid, fd) => (pid, 4, fd as u64),
            Entry::NsDir(pid) => (pid, 5, 0),
            Entry::Rule(pid, i) => (pid, 6, i as u64),
            Entry::Cwd(pid) => (pid, 7, 0),
            Entry::Parent(pid) => (pid, 8, 0),
            Entry::WaitDir(pid) => (pid, 9, 0),
            Entry::Wait(pid, child) => (pid, 10, child),
            Entry::WaitFor(pid, select, nohang) => {
                let (tag, id) = match select {
                    Select::Any => (0, 0),
                    Select::Group(group) => (1, group),
                    Select::Child(child) => (2, child),
                };
                let index = id | tag << SELECT_SHIFT | u64::from(nohang) << NOHANG_SHIFT;
                (pid, 14, index)
            }
            Entry::FdFlags(pid) => (pid, 15, 0),
            Entry::User(pid) => (pid, 11, 0),
            Entry::Note(pid) => (pid, 12, 0),
            Entry::NotePg(pid) => (pid, 13, 0),
        };
        NodeId(((pid + 1) << PID_SHIFT) | (kind << KIND_SHIFT) | (index & INDEX_MASK))
    }

    fn unpack(id: NodeId) -> Result<Self> {
        let pid = id.0 >> PID_SHIFT;
        let kind = (id.0 >> KIND_SHIFT) & 0xff;
        let index = (id.0 & INDEX_MASK) as usize;
        if pid == 0 {
            return match kind {
                0 => Ok(Entry::Root),
                1 => Ok(Entry::Myself),
                _ => Err(FileSystemError::Stale),
            };
        }
        let pid = pid - 1;
        Ok(match kind {
            0 => Entry::Proc(pid),
            1 => Entry::Ctrl(pid),
            2 => Entry::Status(pid),
            3 => Entry::FdDir(pid),
            4 => Entry::Fd(pid, index),
            5 => Entry::NsDir(pid),
            6 => Entry::Rule(pid, index),
            7 => Entry::Cwd(pid),
            8 => Entry::Parent(pid),
            9 => Entry::WaitDir(pid),
            10 => Entry::Wait(pid, index as u64),
            11 => Entry::User(pid),
            12 => Entry::Note(pid),
            13 => Entry::NotePg(pid),
            14 => {
                let id = index as u64 & ((1 << SELECT_SHIFT) - 1);
                let select = match (index as u64 >> SELECT_SHIFT) & 3 {
                    0 => Select::Any,
                    1 => Select::Group(id),
                    _ => Select::Child(id),
                };
                Entry::WaitFor(pid, select, (index as u64 >> NOHANG_SHIFT) & 1 != 0)
            }
            15 => Entry::FdFlags(pid),
            _ => return Err(FileSystemError::Stale),
        })
    }

    fn pid(self) -> Option<u64> {
        match self {
            Entry::Root | Entry::Myself => None,
            Entry::Proc(pid)
            | Entry::Ctrl(pid)
            | Entry::Status(pid)
            | Entry::FdDir(pid)
            | Entry::Fd(pid, _)
            | Entry::NsDir(pid)
            | Entry::Rule(pid, _)
            | Entry::Cwd(pid)
            | Entry::Parent(pid)
            | Entry::WaitDir(pid)
            | Entry::Wait(pid, _)
            | Entry::WaitFor(pid, ..)
            | Entry::FdFlags(pid)
            | Entry::User(pid)
            | Entry::Note(pid)
            | Entry::NotePg(pid) => Some(pid),
        }
    }

    fn kind(self) -> NodeKind {
        match self {
            Entry::Root
            | Entry::Proc(_)
            | Entry::FdDir(_)
            | Entry::NsDir(_)
            | Entry::WaitDir(_) => NodeKind::Directory,
            Entry::Myself | Entry::Fd(..) | Entry::Parent(_) => NodeKind::Symlink,
            Entry::Ctrl(_)
            | Entry::Status(_)
            | Entry::Rule(..)
            | Entry::Cwd(_)
            | Entry::Wait(..)
            | Entry::WaitFor(..)
            | Entry::FdFlags(_)
            | Entry::User(_)
            | Entry::Note(_)
            | Entry::NotePg(_) => NodeKind::File,
        }
    }
}

/// The fixed contents of a process directory.
const PROC_FILES: &[(&str, fn(u64) -> Entry)] = &[
    ("ctrl", Entry::Ctrl),
    ("status", Entry::Status),
    ("fd", Entry::FdDir),
    ("ns", Entry::NsDir),
    ("cwd", Entry::Cwd),
    ("parent", Entry::Parent),
    ("wait", Entry::WaitDir),
    ("user", Entry::User),
    ("fdflags", Entry::FdFlags),
    ("note", Entry::Note),
    ("notepg", Entry::NotePg),
];

/// The task behind `pid`, if it still runs.
fn alive(pid: u64) -> Result<TaskInfo> {
    task::info(pid)
        .filter(|info| info.state != State::Dead)
        .ok_or(FileSystemError::NotFound)
}

/// Checks that `entry` still exists: its task runs and its fd or rule is still there.
fn check(entry: Entry) -> Result<TaskInfo> {
    let info = match entry.pid() {
        Some(pid) => alive(pid)?,
        None => return Ok(task::info(task::current()).ok_or(FileSystemError::Stale)?),
    };
    let exists = match entry {
        Entry::Fd(pid, fd) => fd_target(pid, fd).is_some(),
        Entry::Rule(pid, i) => rule_text(pid, i).is_some(),
        Entry::Parent(_) => info.parent.is_some(),
        Entry::Wait(pid, child) => task::children_of(pid).contains(&child),
        _ => true,
    };
    if exists {
        Ok(info)
    } else {
        Err(FileSystemError::NotFound)
    }
}

fn wait_for(pid: u64, name: &str) -> Option<Entry> {
    let (name, nohang) = match name.strip_suffix(".nohang") {
        Some(name) => (name, true),
        None => (name, false),
    };
    let id = |text: &str| text.parse().ok().filter(|&id: &u64| id < 1 << SELECT_SHIFT);
    let select = if name == "any" {
        Select::Any
    } else if let Some(group) = name.strip_prefix('g') {
        Select::Group(id(group)?)
    } else if nohang {
        Select::Child(id(name)?)
    } else {
        return None;
    };
    Some(Entry::WaitFor(pid, select, nohang))
}

/// The flags of `open` for each descriptor of `pid`.
fn fd_flags(pid: u64) -> Option<String> {
    let fds = task::fds_of(pid)?;
    let fds = fds.lock();
    Some(
        fds.fds()
            .map(|(fd, file)| {
                let mut flags = 0;
                if file.mode().is_read() {
                    flags |= open_flags::READ;
                }
                if file.mode().is_write() {
                    flags |= open_flags::WRITE;
                }
                if file.is_append() {
                    flags |= open_flags::APPEND;
                }
                format!("{} {}\n", fd, flags)
            })
            .collect(),
    )
}

fn state_name(state: State) -> &'static str {
    match state {
        State::Ready => "ready",
        State::Running => "running",
        State::Blocked => "blocked",
        State::Dead => "dead",
    }
}

fn status_text(info: &TaskInfo) -> String {
    let parent = info.parent.map_or(String::from("-"), |p| p.to_string());
    let job = info.job.map_or(String::from("-"), |job| job.to_string());
    let fds = task::fds_of(info.id).map_or(0, |fds| fds.lock().fds().count());
    format!(
        "pid {}\nprocess {}\ngroup {}\nparent {}\njob {}\nname {}\nstate {}\nfds {}\n",
        info.id,
        info.process,
        info.group,
        parent,
        job,
        info.name,
        state_name(info.state),
        fds
    )
}

/// Where descriptor `fd` of `pid` leads: its path, or `pipe:read`/`pipe:write`.
fn fd_target(pid: u64, fd: usize) -> Option<String> {
    let file = task::fds_of(pid)?.lock().get(fd)?;
    Some(match file.path() {
        Some(path) => path.to_string(),
        None if file.mode().is_read() => String::from("pipe:read"),
        None => String::from("pipe:write"),
    })
}

/// Rule `i` of `pid`'s namespace as `ordering target [source]`.
fn rule_text(pid: u64, i: usize) -> Option<String> {
    let ns = task::namespace_of(pid)?;
    let rule = ns.rules().get(i)?;
    Some(match &rule.source {
        Some(source) => format!("{} {} {}\n", rule.ordering.name(), rule.target, source),
        None => format!("{} {}\n", rule.ordering.name(), rule.target),
    })
}

fn symlink_target(entry: Entry, info: &TaskInfo) -> Result<String> {
    match entry {
        Entry::Myself => Ok(info.id.to_string()),
        Entry::Fd(pid, fd) => fd_target(pid, fd).ok_or(FileSystemError::NotFound),
        Entry::Parent(_) => info
            .parent
            .map(|p| format!("../{}", p))
            .ok_or(FileSystemError::NotFound),
        _ => Err(FileSystemError::InvalidArgument),
    }
}

/// The exit code, or -1 and the note that ended the child.
fn end_text(end: &End) -> String {
    match end {
        End::Exited(code) => format!("{}\n", code),
        End::Killed(note) => format!("-1 {}\n", note),
    }
}

/// The contents of a readable file; generated on each read.
fn contents(entry: Entry, info: &TaskInfo) -> Result<String> {
    match entry {
        Entry::Status(_) => Ok(status_text(info)),
        Entry::Cwd(pid) => task::cwd_of(pid)
            .map(|cwd| format!("{}\n", cwd))
            .ok_or(FileSystemError::NotFound),
        Entry::Rule(pid, i) => rule_text(pid, i).ok_or(FileSystemError::NotFound),
        // Only the parent may collect the status, or it would be lost to it.
        Entry::Wait(pid, _) if pid != task::current() => Err(FileSystemError::PermissionDenied),
        Entry::Wait(_, child) => match task::wait_children(Select::Child(child), false)? {
            Children::Exited(_, end) => Ok(end_text(&end)),
            _ => Err(FileSystemError::NotFound),
        },
        Entry::WaitFor(pid, ..) if pid != task::current() => Err(FileSystemError::PermissionDenied),
        Entry::WaitFor(_, select, nohang) => match task::wait_children(select, nohang)? {
            Children::Exited(child, end) => Ok(format!("{} {}", child, end_text(&end))),
            Children::Running => Ok(String::from("0 0\n")),
            Children::None => Err(FileSystemError::NotFound),
        },
        Entry::FdFlags(pid) => fd_flags(pid).ok_or(FileSystemError::NotFound),
        Entry::User(pid) => {
            let cred = task::credentials_of(pid).ok_or(FileSystemError::NotFound)?;
            let groups: Vec<String> = cred.groups.iter().map(u32::to_string).collect();
            Ok(format!(
                "uid {}\ngid {}\ngroups {}\n",
                cred.uid,
                cred.gid,
                groups.join(" ")
            ))
        }
        Entry::Ctrl(_) | Entry::Note(_) | Entry::NotePg(_) => {
            Err(FileSystemError::PermissionDenied)
        }
        _ => Err(FileSystemError::IsADirectory),
    }
}

fn kill_error(err: KillError) -> FileSystemError {
    match err {
        KillError::NotFound => FileSystemError::NotFound,
        KillError::Protected => FileSystemError::PermissionDenied,
    }
}

fn note_text(text: &str) -> Result<&str> {
    let note = text.trim();
    if note.is_empty() || note.len() > task::note::MAX_NOTE {
        return Err(FileSystemError::InvalidArgument);
    }
    Ok(note)
}

fn control(pid: u64, command: &str) -> Result<()> {
    let mut args = command.trim().split(" ");
    let Some(command) = args.next() else {
        return Ok(());
    };
    let args = args.collect::<Vec<_>>();

    match command {
        "dead" => task::kill(pid).map_err(kill_error),
        "group" => {
            let [group] = args[..] else {
                return Err(FileSystemError::InvalidArgument);
            };
            let group = group
                .parse()
                .map_err(|_| FileSystemError::InvalidArgument)?;
            task::note::set_group(pid, group).map_err(kill_error)
        }
        "job" => task::note::start_job(pid).map_err(kill_error),
        "notejob" => note_job(&args),
        "attach" => attach::attach(pid, &args),
        "detach" => attach::detach(pid, &args),
        "dup" => dup(pid, &args),
        _ => Err(FileSystemError::InvalidArgument),
    }
}

/// `notejob JOB NOTE`: posts a note to every process of a job. Only sys may, as they can
/// belong to any user.
fn note_job(args: &[&str]) -> Result<()> {
    let [job, note] = args else {
        return Err(FileSystemError::InvalidArgument);
    };
    let job = job.parse().map_err(|_| FileSystemError::InvalidArgument)?;
    if task::credentials_of(task::current()).is_none_or(|cred| cred.uid != Credentials::SYS) {
        return Err(FileSystemError::PermissionDenied);
    }
    task::note::post_job(job, note_text(note)?).map_err(kill_error)
}

/// `dup OLD NEW`: makes descriptor `NEW` the same open file as `OLD`.
fn dup(pid: u64, args: &[&str]) -> Result<()> {
    let [old, new] = args else {
        return Err(FileSystemError::InvalidArgument);
    };
    let parse = |fd: &str| fd.parse().map_err(|_| FileSystemError::InvalidArgument);
    let (old, new) = (parse(old)?, parse(new)?);
    let fds = task::fds_of(pid).ok_or(FileSystemError::NotFound)?;
    let mut fds = fds.lock();
    fds.get(old).ok_or(FileSystemError::NotFound)?;
    if old == new {
        return Ok(());
    }
    // Closing can block (e.g. a pipe end), so it happens after the lock.
    if new >= abi::MAX_FDS {
        return Err(FileSystemError::InvalidArgument);
    }
    let replaced = fds.remove(new);
    fds.dup_to(old, new);
    drop(fds);
    drop(replaced);
    Ok(())
}

/// Changes the working directory of `pid`. A relative path starts from that
/// directory. The real path is stored, without symlinks or `..`.
fn change_dir(pid: u64, text: &str) -> Result<()> {
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        return Err(FileSystemError::NotFound);
    }
    let full = if text.starts_with('/') {
        String::from(text)
    } else {
        let cwd = task::cwd_of(pid).ok_or(FileSystemError::NotFound)?;
        format!("{}/{}", cwd, text)
    };
    let path = fs::enter_dir(&full)?;
    task::set_cwd_of(pid, path).ok_or(FileSystemError::NotFound)
}

pub struct ProcProvider;

impl FileSystemProvider for ProcProvider {
    fn attach<A: Attaching>(_args: &str, _: A) -> Result<Self>
    where
        Self: Sized,
    {
        Ok(Self)
    }

    fn root(&self) -> Result<NodeId> {
        Ok(Entry::Root.pack())
    }

    fn walk(&self, node: NodeId, name: &str) -> Result<NodeId> {
        let entry = Entry::unpack(node)?;
        check(entry)?;
        let found = match entry {
            Entry::Root if name == "self" => Entry::Myself,
            Entry::Root => {
                let pid = name.parse().map_err(|_| FileSystemError::NotFound)?;
                Entry::Proc(pid)
            }
            Entry::Proc(pid) => {
                let (_, make) = PROC_FILES
                    .iter()
                    .find(|(n, _)| *n == name)
                    .ok_or(FileSystemError::NotFound)?;
                make(pid)
            }
            Entry::FdDir(pid) => {
                let fd = name.parse().map_err(|_| FileSystemError::NotFound)?;
                Entry::Fd(pid, fd)
            }
            Entry::NsDir(pid) => {
                let i = name.parse().map_err(|_| FileSystemError::NotFound)?;
                Entry::Rule(pid, i)
            }
            Entry::WaitDir(pid) => match name.parse() {
                Ok(child) if child <= INDEX_MASK => Entry::Wait(pid, child),
                Ok(_) => return Err(FileSystemError::NotFound),
                Err(_) => wait_for(pid, name).ok_or(FileSystemError::NotFound)?,
            },
            _ => return Err(FileSystemError::NotADirectory),
        };
        // Bigger fds or rule indexes would not survive packing
        if let Entry::Fd(_, i) | Entry::Rule(_, i) = found
            && i as u64 > INDEX_MASK
        {
            return Err(FileSystemError::NotFound);
        }
        check(found)?;
        Ok(found.pack())
    }

    fn stat(&self, node: NodeId) -> Result<Metadata> {
        let entry = Entry::unpack(node)?;
        let info = check(entry)?;
        let (kind, perms) = match entry.kind() {
            NodeKind::Directory => (NodeData::Directory, 0o555),
            NodeKind::Symlink => (
                NodeData::Symlink {
                    target: symlink_target(entry, &info)?,
                },
                0o777,
            ),
            _ if matches!(entry, Entry::Ctrl(_) | Entry::Note(_) | Entry::NotePg(_)) => {
                (NodeData::File { size: None }, 0o200)
            }
            _ if matches!(entry, Entry::Cwd(_)) => (NodeData::File { size: None }, 0o644),
            _ => (NodeData::File { size: None }, 0o444),
        };
        Ok(Metadata {
            kind,
            perms: Permissions::from_octal(perms),
            owner: entry
                .pid()
                .and_then(task::credentials_of)
                .map_or(Owner::default(), |cred| cred.owner()),
            modified: None,
            generation: 0,
        })
    }

    fn read(&self, node: NodeId, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let entry = Entry::unpack(node)?;
        // Reading a wait collects the child, so reading on must be the end of
        // the file, not another wait.
        if offset > 0 && matches!(entry, Entry::Wait(..) | Entry::WaitFor(..)) {
            return Ok(0);
        }
        let info = check(entry)?;
        let text = contents(entry, &info)?;
        let bytes = text.as_bytes();
        let start = (offset as usize).min(bytes.len());
        let len = buf.len().min(bytes.len() - start);
        buf[..len].copy_from_slice(&bytes[start..start + len]);
        Ok(len)
    }

    fn read_dir(&self, node: NodeId, _cursor: u64, out: &mut Vec<DirEntry>) -> Result<Option<u64>> {
        let entry = Entry::unpack(node)?;
        let info = check(entry)?;
        let mut push = |name: String, entry: Entry| {
            out.push(DirEntry {
                name,
                node: entry.pack(),
                kind: entry.kind(),
            })
        };
        match entry {
            Entry::Root => {
                push(String::from("self"), Entry::Myself);
                for pid in task::ids() {
                    if alive(pid).is_ok() {
                        push(pid.to_string(), Entry::Proc(pid));
                    }
                }
            }
            Entry::Proc(pid) => {
                for (name, make) in PROC_FILES {
                    if *name == "parent" && info.parent.is_none() {
                        continue;
                    }
                    push(String::from(*name), make(pid));
                }
            }
            Entry::FdDir(pid) => {
                let fds: Vec<usize> = task::fds_of(pid)
                    .map(|fds| fds.lock().fds().map(|(fd, _)| fd).collect())
                    .unwrap_or_default();
                for fd in fds {
                    push(fd.to_string(), Entry::Fd(pid, fd));
                }
            }
            Entry::NsDir(pid) => {
                let count = task::namespace_of(pid).map_or(0, |ns| ns.rules().len());
                for i in 0..count {
                    push(i.to_string(), Entry::Rule(pid, i));
                }
            }
            Entry::WaitDir(pid) => {
                for child in task::children_of(pid) {
                    push(child.to_string(), Entry::Wait(pid, child));
                }
            }
            _ => return Err(FileSystemError::NotADirectory),
        }
        Ok(None)
    }

    fn write(&self, node: NodeId, _offset: u64, buf: &[u8]) -> Result<usize> {
        let entry = Entry::unpack(node)?;
        check(entry)?;
        let text = core::str::from_utf8(buf).map_err(|_| FileSystemError::InvalidData)?;
        match entry {
            Entry::Ctrl(pid) => control(pid, text.trim())?,
            Entry::Note(pid) => {
                task::note::post(pid, note_text(text)?).map_err(kill_error)?;
            }
            Entry::NotePg(pid) => {
                let group = task::note::group_of(pid).ok_or(FileSystemError::NotFound)?;
                task::note::post_group(group, note_text(text)?);
            }
            Entry::Cwd(pid) => change_dir(pid, text)?,
            _ if entry.kind() == NodeKind::Directory => return Err(FileSystemError::IsADirectory),
            _ => return Err(FileSystemError::PermissionDenied),
        }
        Ok(buf.len())
    }
}

pub fn init() -> Result<()> {
    fs::attach(
        &Path::root().join("proc"),
        AttachSpec {
            provider: String::from("proc"),
            args: String::new(),
        },
    )?;
    Ok(())
}
