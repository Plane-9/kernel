use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;

use crate::{
    console,
    fs::{self, Metadata, NodeData, Path, Permissions, PermissionsBits},
    shell::{
        coreutils::helper::parse_flags,
        io::{self, Out, Status, stdout},
    },
    task,
};

// Bright colors, since the console has no bold.
const DIR_COLOR: u8 = 94;
const LINK_COLOR: u8 = 96;
const EXEC_COLOR: u8 = 92;
const BROKEN_COLOR: u8 = 91;

struct Options {
    long: bool,
    all: bool,
    almost_all: bool,
    one_per_line: bool,
    dir_itself: bool,
    classify: bool,
    color: bool,
}

/// One name to print: an operand or a directory entry, with the metadata of the node
/// itself (a symlink is not followed).
struct Item {
    name: String,
    path: Path,
    meta: Metadata,
}

pub fn ls(args: &[&str]) -> Status {
    let (flags, mut operands) = parse_flags(args, "ls", "laA1dF")?;
    let terminal = io::is_terminal(io::STDOUT);
    let opts = Options {
        long: flags.has('l'),
        all: flags.has('a'),
        almost_all: flags.has('A'),
        one_per_line: flags.has('1') || !terminal,
        dir_itself: flags.has('d'),
        classify: flags.has('F'),
        color: terminal,
    };
    if operands.is_empty() {
        operands.push(".");
    }

    let cwd = task::cwd();
    let mut status = Ok(());
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for operand in &operands {
        let path = cwd.join(operand);
        let meta = match fs::stat_no_follow(&path) {
            Ok(meta) => meta,
            Err(err) => {
                status = Err(io::report(format_args!(
                    "ls: cannot access '{}': {}",
                    operand, err
                )));
                continue;
            }
        };
        // Like GNU ls, a symlink operand is followed unless its own line was asked for.
        let follow = !(opts.long || opts.classify) || operand.ends_with('/');
        let is_dir = match &meta.kind {
            NodeData::Directory | NodeData::Attachment(_) => true,
            NodeData::Symlink { .. } => follow && fs::is_dir(&path),
            NodeData::File { .. } => false,
        };
        let item = Item {
            name: String::from(*operand),
            path,
            meta,
        };
        if is_dir && !opts.dir_itself {
            dirs.push(item);
        } else {
            files.push(item);
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    dirs.sort_by(|a, b| a.name.cmp(&b.name));

    let mut out = stdout();
    let headers = operands.len() > 1;
    let mut first = files.is_empty();
    if !files.is_empty() {
        print_items(&mut out, &files, &opts)?;
    }
    for dir in &dirs {
        if !first {
            writeln!(out)?;
        }
        first = false;
        if headers {
            writeln!(out, "{}:", dir.name)?;
        }
        match read_items(&dir.path, &opts) {
            Ok(items) => {
                if opts.long {
                    let blocks: u64 = items
                        .iter()
                        .filter(|item| item.meta.is_file())
                        .map(|item| size(item).div_ceil(1024))
                        .sum();
                    writeln!(out, "total {}", blocks)?;
                }
                print_items(&mut out, &items, &opts)?;
            }
            Err(err) => {
                status = Err(io::report(format_args!(
                    "ls: cannot open directory '{}': {}",
                    dir.name, err
                )));
            }
        }
    }
    status
}

fn read_items(dir: &Path, opts: &Options) -> fs::Result<Vec<Item>> {
    let mut items = Vec::new();
    if opts.all {
        for name in [".", ".."] {
            let path = dir.join(name);
            items.push(Item {
                name: String::from(name),
                meta: fs::stat(&path)?,
                path,
            });
        }
    }
    for entry in fs::read_dir(dir)? {
        if entry.name.starts_with('.') && !(opts.all || opts.almost_all) {
            continue;
        }
        let path = dir.join(&entry.name);
        // An entry can vanish between the listing and the stat, as in /proc.
        let Ok(meta) = fs::stat_no_follow(&path) else {
            continue;
        };
        items.push(Item {
            name: entry.name,
            path,
            meta,
        });
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(items)
}

fn print_items(out: &mut Out, items: &[Item], opts: &Options) -> Status {
    if opts.long {
        let width = items
            .iter()
            .map(|item| digits(size(item)))
            .max()
            .unwrap_or(1);
        for item in items {
            write!(
                out,
                "{}{} 1 root root {:>width$} ",
                type_char(&item.meta),
                mode(&item.meta.perms),
                size(item),
            )?;
            write_name(out, item, opts)?;
            if let NodeData::Symlink { target } = &item.meta.kind {
                write!(out, " -> ")?;
                let target_meta = fs::stat(&item.path).ok();
                write_styled(out, target, target_style(target_meta.as_ref()), opts)?;
                if opts.classify
                    && let Some(meta) = &target_meta
                {
                    write_suffix(out, classify_char(meta))?;
                }
            }
            writeln!(out)?;
        }
        return Ok(());
    }

    if opts.one_per_line {
        for item in items {
            write_name(out, item, opts)?;
            writeln!(out)?;
        }
        return Ok(());
    }
    write_columns(out, items, opts)
}

/// Lays names out top to bottom, then left to right, in as few rows as fit the screen.
fn write_columns(out: &mut Out, items: &[Item], opts: &Options) -> Status {
    const GAP: usize = 2;
    if items.is_empty() {
        return Ok(());
    }
    let screen = console::dimensions().0.max(1);
    let widths: Vec<usize> = items
        .iter()
        .map(|item| item.name.chars().count() + usize::from(suffix(item, opts).is_some()))
        .collect();

    let mut rows = items.len();
    let mut cols_width = Vec::new();
    for try_rows in 1..=items.len() {
        let cols = items.len().div_ceil(try_rows);
        let col_widths: Vec<usize> = (0..cols)
            .map(|c| {
                widths[c * try_rows..((c + 1) * try_rows).min(items.len())]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let total: usize = col_widths.iter().sum::<usize>() + GAP * (cols - 1);
        if total < screen || try_rows == items.len() {
            rows = try_rows;
            cols_width = col_widths;
            break;
        }
    }

    for row in 0..rows {
        for (col, col_width) in cols_width.iter().enumerate() {
            let i = col * rows + row;
            let Some(item) = items.get(i) else { break };
            write_name(out, item, opts)?;
            if items.get(i + rows).is_some() {
                write!(out, "{:pad$}", "", pad = col_width - widths[i] + GAP)?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

fn write_name(out: &mut Out, item: &Item, opts: &Options) -> Status {
    write_styled(out, &item.name, style(item), opts)?;
    write_suffix(out, suffix(item, opts))
}

fn write_styled(out: &mut Out, text: &str, color: Option<u8>, opts: &Options) -> Status {
    match color {
        Some(code) if opts.color => write!(out, "\x1b[{}m{}\x1b[0m", code, text)?,
        _ => write!(out, "{}", text)?,
    }
    Ok(())
}

fn write_suffix(out: &mut Out, suffix: Option<char>) -> Status {
    if let Some(c) = suffix {
        write!(out, "{}", c)?;
    }
    Ok(())
}

fn style(item: &Item) -> Option<u8> {
    match item.meta.kind {
        NodeData::Symlink { .. } if fs::exists(&item.path) => Some(LINK_COLOR),
        NodeData::Symlink { .. } => Some(BROKEN_COLOR),
        _ => target_style(Some(&item.meta)),
    }
}

/// The color of what a symlink points to; `None` is a dangling link.
fn target_style(meta: Option<&Metadata>) -> Option<u8> {
    match meta {
        None => Some(BROKEN_COLOR),
        Some(meta) => match meta.kind {
            NodeData::Directory | NodeData::Attachment(_) => Some(DIR_COLOR),
            NodeData::Symlink { .. } => Some(LINK_COLOR),
            NodeData::File { .. } if is_executable(&meta.perms) => Some(EXEC_COLOR),
            NodeData::File { .. } => None,
        },
    }
}

/// `-F`: in a long listing a symlink is classified after its target instead.
fn suffix(item: &Item, opts: &Options) -> Option<char> {
    if !opts.classify || (opts.long && item.meta.is_symlink()) {
        return None;
    }
    classify_char(&item.meta)
}

fn classify_char(meta: &Metadata) -> Option<char> {
    match meta.kind {
        NodeData::Directory | NodeData::Attachment(_) => Some('/'),
        NodeData::Symlink { .. } => Some('@'),
        NodeData::File { .. } if is_executable(&meta.perms) => Some('*'),
        NodeData::File { .. } => None,
    }
}

fn is_executable(perms: &Permissions) -> bool {
    perms.owner.execute || perms.group.execute || perms.other.execute
}

/// Attachments are mount points, shown as the directories they open into.
fn type_char(meta: &Metadata) -> char {
    match meta.kind {
        NodeData::File { .. } => '-',
        NodeData::Directory | NodeData::Attachment(_) => 'd',
        NodeData::Symlink { .. } => 'l',
    }
}

fn mode(perms: &Permissions) -> String {
    let bits = |b: &PermissionsBits| {
        format!(
            "{}{}{}",
            if b.read { 'r' } else { '-' },
            if b.write { 'w' } else { '-' },
            if b.execute { 'x' } else { '-' }
        )
    };
    format!(
        "{}{}{}",
        bits(&perms.owner),
        bits(&perms.group),
        bits(&perms.other)
    )
}

/// A symlink's size is the length of its target, as on Linux.
fn size(item: &Item) -> u64 {
    match &item.meta.kind {
        NodeData::File { size } => size.unwrap_or(0),
        NodeData::Symlink { target } => target.len() as u64,
        _ => 0,
    }
}

fn digits(n: u64) -> usize {
    n.checked_ilog10().map_or(1, |d| d as usize + 1)
}
