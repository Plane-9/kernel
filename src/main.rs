// SPDX-License-Identifier: MPL-2.0

//! Boots the kernel image in QEMU.

mod options;
mod screen;

use options::{Firmware, Options, Terminal};
use ovmf_prebuilt::{Arch, FileType, Prebuilt, Source};
use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, ExitStatus, Stdio, exit};
use std::thread;
use std::time::{Duration, Instant};

// Set by the build script.
const UEFI_PATH: &str = env!("UEFI_PATH");
const BIOS_PATH: &str = env!("BIOS_PATH");

/// The exit codes of the runner itself, as `timeout` uses them.
const TIMED_OUT: i32 = 124;
const RUNNER_FAILED: i32 = 125;

/// What a test run passes to the kernel. Parameters of the user come later, so they win.
const TEST_PARAMS: &str = "serial=log debugcon=on panic=exit";
/// Skips the disk, the login and the services.
const KERNEL_ONLY_PARAMS: &str = "init=/bin/testrun root=ram";

/// How the machine ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// The guest ended it with this status.
    Guest(i32),
    /// The window was closed, or the machine rebooted under `-no-reboot`.
    Closed,
    TimedOut,
    QemuFailed,
}

fn main() {
    let options = match options::parse(env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            print!("{}", options::USAGE);
            return;
        }
        Err(error) => fail(&format!("{error}\n\n{}", options::USAGE)),
    };
    let log = options
        .log
        .clone()
        .unwrap_or_else(|| root().join("target/run.log"));

    let mut cmd = Command::new("qemu-system-x86_64");
    add_machine(&mut cmd, &options);
    add_screen(&mut cmd, &options);
    add_console(&mut cmd, &options, &log);
    add_disk(&mut cmd, &options);
    add_network(&mut cmd);
    add_boot_image(&mut cmd, options.firmware);
    add_params(&mut cmd, &options);
    cmd.args(&options.qemu_args);

    let mut qemu = cmd
        .spawn()
        .unwrap_or_else(|e| fail(&format!("cannot run qemu-system-x86_64: {e}")));
    let end = wait(&mut qemu, options.timeout);
    let code = exit_code(&end, options.is_test());
    if options.is_test() && code != 0 {
        print_log(&log);
    }
    match end {
        End::TimedOut => eprintln!("runner: timed out"),
        End::Closed if code != 0 => eprintln!("runner: the machine ended without a status"),
        End::QemuFailed => eprintln!("runner: QEMU failed"),
        End::Closed | End::Guest(_) => {}
    }
    exit(code);
}

fn fail(message: &str) -> ! {
    eprintln!("runner: {message}");
    exit(RUNNER_FAILED);
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Doubles the commas, which separate the options of a QEMU argument.
fn escape(value: &str) -> String {
    value.replace(',', ",,")
}

fn escape_path(path: &Path) -> String {
    escape(&path.display().to_string())
}

/// Acceleration, processor, memory and the debug-exit device.
fn add_machine(cmd: &mut Command, options: &Options) {
    let kvm = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok();
    cmd.args(["-accel", if kvm { "kvm" } else { "tcg" }]);
    // The default processor of QEMU has no RDRAND.
    let default_cpu = if kvm { "host" } else { "max" };
    cmd.args(["-cpu", options.cpu.as_deref().unwrap_or(default_cpu)]);
    cmd.args(["-m", &options.memory]);

    // Lets the guest exit QEMU.
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    if options.gdb {
        cmd.args(["-gdb", "tcp::1234", "-S"]);
        eprintln!("runner: waiting for gdb on port 1234");
    }
}

fn add_screen(cmd: &mut Command, options: &Options) {
    let window = options.terminal == Terminal::Window;
    cmd.args(["-display", if window { "gtk" } else { "none" }]);

    let resolution = options
        .resolution
        .or_else(|| window.then(screen::window_size).flatten());
    if let Some((width, height)) = resolution {
        let width = screen::supported_width(width);
        cmd.args(["-vga", "none", "-device"]);
        cmd.arg(format!("VGA,edid=on,xres={width},yres={height}"));
    }
}

fn add_console(cmd: &mut Command, options: &Options, log: &Path) {
    if options.is_test() {
        // The firmware writes to the serial port too, so commands use the debug console.
        cmd.arg("-serial")
            .arg(format!("file:{}", escape_path(log)))
            .args(["-chardev", "stdio,id=terminal"])
            .args(["-device", "isa-debugcon,iobase=0xe9,chardev=terminal"])
            .args(["-monitor", "none"])
            .stdin(Stdio::null());
    } else if options.terminal == Terminal::Headless {
        cmd.args(["-serial", "stdio", "-monitor", "none"]);
    } else {
        cmd.args(["-serial", "mon:stdio"]);
    }
    if options.is_test() || options.terminal == Terminal::Headless {
        cmd.arg("-no-reboot");
    }
}

fn add_disk(cmd: &mut Command, options: &Options) {
    let path = match &options.disk {
        Some(path) => path.clone(),
        None if !options.is_test() => root().join("disk.img"),
        None if options.full => make_test_disk(),
        None => return,
    };
    if !path.exists() {
        fail(&format!(
            "no disk at {}: run scripts/make-disk.sh",
            path.display()
        ));
    }
    let snapshot = if options.snapshot || options.is_test() {
        "on"
    } else {
        "off"
    };
    cmd.arg("-drive").arg(format!(
        "file={},format=raw,if=none,id=hd0,snapshot={snapshot}",
        escape_path(&path)
    ));
    cmd.args(["-device", "virtio-blk-pci,drive=hd0"]);
}

/// Makes a new disk with the current programs, so `disk.img` keeps its users and files.
fn make_test_disk() -> PathBuf {
    let path = root().join("target/test-disk.img");
    let new = path.with_extension(format!("{}.img", process::id()));
    let output = Command::new(root().join("scripts/make-disk.sh"))
        .arg("-o")
        .arg(&new)
        .output()
        .unwrap_or_else(|e| fail(&format!("cannot run make-disk.sh: {e}")));
    if !output.status.success() {
        let _ = fs::remove_file(&new);
        fail(&format!(
            "cannot make the test disk:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    // Replaced at once, since another run may be about to open it.
    fs::rename(&new, &path).unwrap_or_else(|e| fail(&format!("cannot move the test disk: {e}")));
    path
}

fn add_network(cmd: &mut Command) {
    cmd.args(["-netdev", "user,id=net0"]);
    // An empty `romfile` disables the PXE boot ROM.
    cmd.args(["-device", "virtio-net-pci,netdev=net0,romfile="]);
}

fn add_boot_image(cmd: &mut Command, firmware: Firmware) {
    let image = match firmware {
        Firmware::Uefi => UEFI_PATH,
        Firmware::Bios => BIOS_PATH,
    };
    // Without `snapshot=on` the image is locked, and only one machine can run.
    cmd.arg("-drive")
        .arg(format!("format=raw,file={image},snapshot=on"));

    if let Firmware::Uefi = firmware {
        add_ovmf(cmd);
    }
}

fn add_ovmf(cmd: &mut Command) {
    let prebuilt =
        Prebuilt::fetch(Source::LATEST, "target/ovmf").expect("failed to update prebuilt");
    let code = prebuilt.get_file(Arch::X64, FileType::Code);
    let vars = prebuilt.get_file(Arch::X64, FileType::Vars);

    cmd.arg("-drive").arg(format!(
        "if=pflash,format=raw,unit=0,file={},readonly=on",
        code.display()
    ));
    // To keep changes (e.g. enrolled secure boot keys), copy vars and drop `snapshot=on`.
    cmd.arg("-drive").arg(format!(
        "if=pflash,format=raw,unit=1,file={},snapshot=on",
        vars.display()
    ));
}

/// Passes the kernel parameters, and the commands to run.
fn add_params(cmd: &mut Command, options: &Options) {
    let mut params = Vec::new();
    if options.is_test() {
        params.push(TEST_PARAMS);
        if !options.full {
            params.push(KERNEL_ONLY_PARAMS);
        }
    }
    params.extend(options.append.iter().map(String::as_str));

    let mut add = |name: &str, content: &str| {
        cmd.arg("-fw_cfg")
            .arg(format!("name=opt/plane9/{name},string={}", escape(content)));
    };
    if !params.is_empty() {
        add("cmdline", &params.join(" "));
    }
    if options.is_test() {
        add("commands", &options.commands.join("\n"));
    }
}

fn wait(qemu: &mut Child, timeout: Option<Duration>) -> End {
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        match qemu.try_wait() {
            Ok(Some(status)) => return end_of(status),
            Ok(None) => {}
            Err(e) => fail(&format!("cannot wait for QEMU: {e}")),
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            stop(qemu);
            return End::TimedOut;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Asks QEMU to end first, since it restores the settings of the terminal.
fn stop(qemu: &mut Child) {
    let _ = Command::new("kill").arg(qemu.id().to_string()).status();
    for _ in 0..100 {
        if let Ok(Some(_)) = qemu.try_wait() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = qemu.kill();
    let _ = qemu.wait();
}

/// The debug-exit device ends QEMU with `value * 2 + 1`, and the kernel writes its status
/// plus one.
fn end_of(status: ExitStatus) -> End {
    match status.code() {
        Some(0) => End::Closed,
        Some(code) if code >= 3 && code % 2 == 1 => End::Guest(code / 2 - 1),
        _ => End::QemuFailed,
    }
}

fn exit_code(end: &End, is_test: bool) -> i32 {
    match end {
        End::Guest(status) => *status,
        // A test always ends with a status.
        End::Closed => is_test as i32,
        End::TimedOut => TIMED_OUT,
        End::QemuFailed => RUNNER_FAILED,
    }
}

fn print_log(path: &Path) {
    match fs::read(path) {
        Ok(log) => eprintln!(
            "--- log of the kernel ({}) ---\n{}\n---",
            path.display(),
            printable(&String::from_utf8_lossy(&log)).trim()
        ),
        Err(e) => eprintln!("runner: cannot read {}: {e}", path.display()),
    }
}

/// Removes the escape sequences of the firmware, which would clear the terminal.
fn printable(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.next() == Some('[') {
                chars.find(|c| ('@'..='~').contains(c));
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    fn end(code: i32) -> End {
        end_of(ExitStatus::from_raw(code << 8))
    }

    #[test]
    fn decodes_the_status_of_the_guest() {
        assert_eq!(end(3), End::Guest(0));
        assert_eq!(end(5), End::Guest(1));
        assert_eq!(end(255), End::Guest(126));
        assert_eq!(end(0), End::Closed);
        assert_eq!(end(1), End::QemuFailed);
        assert_eq!(end_of(ExitStatus::from_raw(9)), End::QemuFailed);
    }

    #[test]
    fn a_test_without_a_status_fails() {
        assert_eq!(exit_code(&End::Closed, false), 0);
        assert_eq!(exit_code(&End::Closed, true), 1);
    }

    #[test]
    fn removes_escape_sequences() {
        assert_eq!(printable("\x1b[2J\x1b[01;01Hhello\r\n\x1b=ok"), "hello\nok");
    }
}
