// SPDX-License-Identifier: MPL-2.0

//! The command line of the runner.

use std::path::PathBuf;
use std::time::Duration;

pub const USAGE: &str = "\
Usage: cargo run -- uefi|bios [options] [-- QEMU arguments]

  -T, --terminal window|headless  where the machine shows its terminal (default: window)
      --memory SIZE               memory of the machine, as QEMU takes it (default: 128M)
      --cpu MODEL                 processor (default: host with KVM, max without)
      --resolution WxH            screen size, only with uefi (default: fits the screen);
                                  the width is rounded down to a multiple of 8
      --disk PATH                 disk image (default: disk.img)
      --snapshot                  discard what is written to the disk
      --timeout SECONDS           end the machine after this long, with status 124
      --gdb                       wait for gdb on port 1234
      --append 'KEY=VALUE'        add kernel parameters; can be repeated
  -h, --help                      show this help

Test runs:
  -C, --command COMMAND           run a command and end the machine with its status; can be
                                  repeated, and stops at the first that fails
      --full                      run the commands on the full system, not only the kernel
      --log PATH                  file for the log of the kernel (default: target/run.log)

A test run has no disk, or a new one with --full, and never writes to the image it uses.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firmware {
    Uefi,
    Bios,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Window,
    Headless,
}

#[derive(Debug)]
pub struct Options {
    pub firmware: Firmware,
    pub terminal: Terminal,
    pub memory: String,
    pub cpu: Option<String>,
    pub resolution: Option<(u32, u32)>,
    pub disk: Option<PathBuf>,
    pub snapshot: bool,
    pub timeout: Option<Duration>,
    pub gdb: bool,
    pub append: Vec<String>,
    pub commands: Vec<String>,
    pub full: bool,
    pub log: Option<PathBuf>,
    pub qemu_args: Vec<String>,
}

impl Options {
    /// Returns whether the machine runs commands and ends.
    pub fn is_test(&self) -> bool {
        !self.commands.is_empty()
    }
}

/// Parses the arguments after the program name. Returns `None` if they ask for help.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Options>, String> {
    let mut args = args.into_iter();
    let mut firmware = None;
    let mut options = Options {
        firmware: Firmware::Uefi,
        terminal: Terminal::Window,
        memory: "128M".into(),
        cpu: None,
        resolution: None,
        disk: None,
        snapshot: false,
        timeout: None,
        gdb: false,
        append: Vec::new(),
        commands: Vec::new(),
        full: false,
        log: None,
        qemu_args: Vec::new(),
    };

    while let Some(arg) = args.next() {
        // Long options also take their value after `=`.
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        let is_flag = matches!(name, "--snapshot" | "--gdb" | "--full" | "--help" | "--");
        if is_flag && inline.is_some() {
            return Err(format!("{name} takes no value"));
        }
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name {
            "-h" | "--help" => return Ok(None),
            "-T" | "--terminal" => options.terminal = parse_terminal(&value()?)?,
            "--memory" => options.memory = value()?,
            "--cpu" => options.cpu = Some(value()?),
            "--resolution" => options.resolution = Some(parse_resolution(&value()?)?),
            "--disk" => options.disk = Some(value()?.into()),
            "--snapshot" => options.snapshot = true,
            "--timeout" => options.timeout = Some(parse_timeout(&value()?)?),
            "--gdb" => options.gdb = true,
            "--append" => options.append.push(value()?),
            "-C" | "--command" => options.commands.push(parse_command(value()?)?),
            "--full" => options.full = true,
            "--log" => options.log = Some(value()?.into()),
            "--" => options.qemu_args = args.by_ref().collect(),
            _ if name.starts_with('-') => return Err(format!("unknown option: {name}")),
            _ if firmware.is_some() => return Err(format!("unexpected argument: {arg}")),
            _ => firmware = Some(parse_firmware(&arg)?),
        }
    }

    options.firmware = firmware.ok_or("choose uefi or bios")?;
    if !options.is_test() && (options.full || options.log.is_some()) {
        return Err("--full and --log need a command (-C)".into());
    }
    Ok(Some(options))
}

fn parse_firmware(text: &str) -> Result<Firmware, String> {
    match text.to_lowercase().as_str() {
        "uefi" => Ok(Firmware::Uefi),
        "bios" => Ok(Firmware::Bios),
        _ => Err(format!("unknown firmware: {text}")),
    }
}

fn parse_terminal(text: &str) -> Result<Terminal, String> {
    match text {
        "window" => Ok(Terminal::Window),
        "headless" => Ok(Terminal::Headless),
        _ => Err(format!("unknown terminal: {text}")),
    }
}

fn parse_resolution(text: &str) -> Result<(u32, u32), String> {
    text.split_once('x')
        .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)))
        .ok_or_else(|| format!("invalid resolution: {text}"))
}

fn parse_timeout(text: &str) -> Result<Duration, String> {
    text.parse()
        .map(Duration::from_secs)
        .map_err(|_| format!("invalid timeout: {text}"))
}

/// Commands reach the guest one per line.
fn parse_command(text: String) -> Result<String, String> {
    if text.contains('\n') {
        return Err("a command cannot have more than one line".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Option<Options>, String> {
        parse(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn parses_a_test_run() {
        let options = parse_args(&[
            "uefi",
            "-T",
            "headless",
            "-C",
            "echo a",
            "-C",
            "echo b=c",
            "--timeout=5",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(options.firmware, Firmware::Uefi);
        assert_eq!(options.terminal, Terminal::Headless);
        assert_eq!(options.commands, ["echo a", "echo b=c"]);
        assert_eq!(options.timeout, Some(Duration::from_secs(5)));
        assert!(options.is_test());
    }

    #[test]
    fn keeps_values_and_qemu_arguments_as_given() {
        let options = parse_args(&[
            "--append",
            "serial=log",
            "--append=root=ram",
            "--resolution",
            "1024x768",
            "bios",
            "--",
            "-smp",
            "2",
            "--gdb",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(options.append, ["serial=log", "root=ram"]);
        assert_eq!(options.resolution, Some((1024, 768)));
        assert_eq!(options.qemu_args, ["-smp", "2", "--gdb"]);
        assert!(!options.gdb);
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["arm"],
            &["uefi", "bios"],
            &["uefi", "-T"],
            &["uefi", "-T", "serial"],
            &["uefi", "--nope"],
            &["uefi", "--gdb=1"],
            &["uefi", "--resolution", "big"],
            &["uefi", "--full"],
            &["uefi", "-C", "a\nb"],
        ] {
            assert!(parse_args(args).is_err(), "{args:?}");
        }
    }
}
