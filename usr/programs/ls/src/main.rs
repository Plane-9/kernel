#![no_std]
#![no_main]

extern crate alloc;
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use plane9::{
    entry, env, eprintln,
    fs::{self, Metadata, Permissions, PermissionsBits},
    path::{self, PathBuf},
    print, println,
};

entry!(main);

const DIR_COLOR: u8 = 94;
const LINK_COLOR: u8 = 96;
const EXEC_COLOR: u8 = 92;

#[derive(Default)]
struct Options {
    long: bool,
    all: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    File,
    Dir,
    Symlink,
    Attachment,
}

struct Item {
    name: String,
    kind: Kind,
    meta: Option<Metadata>,
}

fn format_with_color(name: &str, color: u8) -> String {
    format!("\x1b[1;{}m{}\x1b[0m", color, name)
}

fn is_executable(perms: &Permissions) -> bool {
    perms.owner().execute || perms.group().execute || perms.other().execute
}

fn colored(item: &Item) -> String {
    match item.kind {
        Kind::Dir | Kind::Attachment => format_with_color(&item.name, DIR_COLOR),
        Kind::Symlink => format_with_color(&item.name, LINK_COLOR),
        Kind::File
            if item
                .meta
                .as_ref()
                .is_some_and(|m| is_executable(&m.permissions())) =>
        {
            format_with_color(&item.name, EXEC_COLOR)
        }
        Kind::File => item.name.clone(),
    }
}

fn rwx(bits: PermissionsBits) -> String {
    let flag = |on: bool, c: char| if on { c } else { '-' };
    [
        flag(bits.read, 'r'),
        flag(bits.write, 'w'),
        flag(bits.execute, 'x'),
    ]
    .iter()
    .collect()
}

/// `YYYY-MM-DD HH:MM` in UTC, from Unix seconds.
fn date(secs: u64) -> String {
    if secs == 0 {
        return "-".to_string();
    }
    // Days to a civil date, after Howard Hinnant's `civil_from_days`.
    let z = (secs / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let rem = secs % 86400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

fn print_long(items: &[Item]) {
    let width = |f: fn(&Metadata) -> u64| {
        items
            .iter()
            .map(|i| i.meta.as_ref().map_or(1, |m| f(m).to_string().len()))
            .max()
            .unwrap_or(1)
    };
    let (uids, gids, width) = (
        width(|m| m.uid() as u64),
        width(|m| m.gid() as u64),
        width(Metadata::len),
    );
    for item in items {
        let kind = match item.kind {
            Kind::File => '-',
            Kind::Dir => 'd',
            Kind::Symlink => 'l',
            Kind::Attachment => 'a',
        };
        match &item.meta {
            Some(meta) => {
                let perms = meta.permissions();
                println!(
                    "{kind}{}{}{} {:>uids$} {:>gids$} {:>width$} {:>16} {}",
                    rwx(perms.owner()),
                    rwx(perms.group()),
                    rwx(perms.other()),
                    meta.uid(),
                    meta.gid(),
                    meta.len(),
                    date(meta.modified()),
                    colored(item),
                );
            }
            // A broken symlink or attachment has nothing to show.
            None => println!(
                "{kind}????????? {:>uids$} {:>gids$} {:>width$} {:>16} {}",
                "?",
                "?",
                "?",
                "?",
                colored(item)
            ),
        }
    }
}

fn print_short(items: &[Item]) {
    for item in items {
        print!("{}  ", colored(item));
    }
    println!();
}

fn list(target: &str, opts: &Options) -> Result<(), String> {
    let path = path::absolute(target).map_err(|_| format!("{target}: invalid path"))?;
    let meta = fs::metadata(&path).map_err(|e| format!("{target}: {e}"))?;

    let mut items = Vec::new();
    if !meta.is_dir() && !meta.is_attachment() {
        items.push(Item {
            name: target.to_string(),
            kind: Kind::File,
            meta: Some(meta),
        });
    } else {
        let entries = fs::read_dir(&path).map_err(|e| format!("{target}: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{target}: {e}"))?;
            if !opts.all && entry.file_name().starts_with('.') {
                continue;
            }
            let kind = if entry.is_dir() {
                Kind::Dir
            } else if entry.is_attachment() {
                Kind::Attachment
            } else if entry.is_symlink() {
                Kind::Symlink
            } else {
                Kind::File
            };
            let name = entry.file_name().to_string();
            items.push(Item {
                meta: fs::metadata(path.join(&name)).ok(),
                name,
                kind,
            });
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        if opts.all {
            for (name, at) in [(".", path.clone()), ("..", path.join(".."))] {
                let item = Item {
                    name: name.to_string(),
                    kind: Kind::Dir,
                    meta: fs::metadata(&at).ok(),
                };
                items.insert(if name == "." { 0 } else { 1 }, item);
            }
        }
    }

    if opts.long {
        print_long(&items);
    } else {
        print_short(&items);
    }
    Ok(())
}

fn main() {
    let mut opts = Options::default();
    let mut targets = Vec::new();
    for arg in env::args().skip(1) {
        match arg.strip_prefix('-') {
            Some(flags) if !flags.is_empty() => {
                for flag in flags.chars() {
                    match flag {
                        'l' => opts.long = true,
                        'a' => opts.all = true,
                        _ => {
                            eprintln!("ls: unknown option -{}", flag);
                            eprintln!("usage: ls [-la] [path...]");
                            return;
                        }
                    }
                }
            }
            _ => targets.push(arg.to_string()),
        }
    }
    if targets.is_empty() {
        let cwd: PathBuf = env::current_dir();
        targets.push(cwd.as_str().to_string());
    }

    let many = targets.len() > 1;
    for (i, target) in targets.iter().enumerate() {
        if many {
            if i > 0 {
                println!();
            }
            println!("{}:", target);
        }
        if let Err(e) = list(target, &opts) {
            eprintln!("ls: {}", e);
        }
    }
}
