# Plane9

## What is it?
It's an operating system based on plan9, that focus heavily in a based file os. Besides being based in Plan9, it is not for research, it's for daily driven usage.

## QEMU + Rustup

### NixOS
#### Direnv
This build offer support to NixOS users, if you are one and uses [direnv](https://wiki.nixos.org/wiki/Direnv), you can easily paste this commands:
```
echo 'use flake' > .envrc
direnv allow
```

### Debian
Install qemu and rustup:
```
sudo apt update && sudo apt install -y rustup qemu-system-x86
```

### Fedora
Install qemu and rustup:
```
sudo dnf upgrade -y
sudo dnf install -y rustup qemu-system-x86
```

### Arch
Install qemu and rustup:
```
sudo pacman -Syu --needed rustup qemu-system-x86
```

## Rust-nightly + Tool-chain
To do the cross-compilations, it's needed to inform the architecture to which it will be compiled. Rust has the cross-compilation, built-in, so you only need to add the tool-chain(Nix users are silent to this step).
```
rustup toolchain install nightly
rustup component add llvm-tools-preview --toolchain nightly
rustup target add x86_64-unknown-none --toolchain nightly
```

### Building User Programs
You can use the `./scripts/build-user.sh` script to build the user programs. They are located in usr/programs.

`init`, `sys9`, `netd` and others live in the `userland` repository: its `install.sh` adds them and their services. Then `./scripts/make-disk.sh` creates `disk.img` with everything.

The build packs `target/userbin` into a `ustar` ramdisk, which the kernel unpacks into `/bin`. Set `PLANE9_USERBIN` to pack another directory.

# Compiling
For compiling you can simply run ```cargo build``` or ```cargo build --release```.

## Running
To can run both in ```uefi``` or ```bios``` mode, you just need to run ```cargo run [mode]```.

`cargo run -- --help` lists the options, such as `-T headless` for a run without a window.

To run commands and get their output and exit status back:
```
cargo run -- uefi -T headless -C 'echo hello' -C 'echo something after hello'
```
This boots only the kernel and the ramdisk. Add `--full` to run them on the full system, with the services of the `userland` repository and a new disk.

### Kernel parameters
`--append 'key=value'` passes parameters to the kernel, which also shows them in `/dev/boot/params`:
- `serial=all|log|off`: what goes to the serial port. `log` leaves the terminal out.
- `debugcon=on|off`: copies the terminal to the debug console of QEMU.
- `init=PATH`: the first program, `/bin/init` by default.
- `root=ram|DEVICE`: `ram` ignores the disk and stays on the ramdisk.
- `panic=halt|exit`: `exit` ends QEMU with status 101.

