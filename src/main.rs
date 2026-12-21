// SPDX-License-Identifier: MPL-2.0

//! Boots the kernel image in QEMU.

use ovmf_prebuilt::{Arch, FileType, Prebuilt, Source};
use std::env;
use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, ExitStatus, exit};

// Set by the build script.
const UEFI_PATH: &str = env!("UEFI_PATH");
const BIOS_PATH: &str = env!("BIOS_PATH");

#[derive(Clone, Copy)]
enum Firmware {
    Uefi,
    Bios,
}

fn main() {
    let firmware = parse_args();

    let mut cmd = Command::new("qemu-system-x86_64");
    add_machine(&mut cmd);
    add_console(&mut cmd, env::var_os("PLANE9_HEADLESS").is_some());
    add_disk(&mut cmd);
    add_network(&mut cmd);
    add_boot_image(&mut cmd, firmware);

    let status = cmd.status().expect("failed to run qemu-system-x86_64");
    exit(exit_code(status));
}

fn parse_args() -> Firmware {
    let mut args = env::args();
    let prog = args.next().unwrap_or_default();
    let usage = format!("Usage: {prog} [uefi|bios]");

    match args.next().map(|s| s.to_lowercase()).as_deref() {
        Some("uefi") => Firmware::Uefi,
        Some("bios") => Firmware::Bios,
        Some("-h" | "--help") => {
            println!("{usage}");
            println!("  uefi  - boot using OVMF (UEFI)");
            println!("  bios  - boot using legacy BIOS");
            exit(0);
        }
        _ => {
            eprintln!("{usage}");
            exit(1);
        }
    }
}

/// Acceleration and the debug-exit device.
fn add_machine(cmd: &mut Command) {
    let kvm = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok();
    cmd.args(["-accel", if kvm { "kvm" } else { "tcg" }]);

    // Lets the guest exit QEMU.
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
}

fn add_console(cmd: &mut Command, headless: bool) {
    if headless {
        cmd.args(["-display", "none"]);
        cmd.args(["-serial", "stdio"]);
        cmd.args(["-monitor", "none"]);
        cmd.arg("-no-reboot");
    } else {
        cmd.args(["-serial", "mon:stdio"]);
        cmd.args(["-display", "gtk"]);
    }
}

fn add_disk(cmd: &mut Command) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("disk.img");
    cmd.arg("-drive")
        .arg(format!("file={},format=raw,if=none,id=hd0", path.display()));
    cmd.args(["-device", "virtio-blk-pci,drive=hd0"]);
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
    cmd.arg("-drive").arg(format!("format=raw,file={image}"));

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

fn exit_code(status: ExitStatus) -> i32 {
    match status.code() {
        Some(0x21) => 0, // guest wrote 0x10 to the debug-exit port
        Some(0x23) => 1, // guest wrote 0x11
        Some(0) => 0,    // window closed normally
        _ => 2,          // unknown fault
    }
}
