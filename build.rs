// SPDX-License-Identifier: MPL-2.0

use std::fs::{self, File};
use std::path::{Path, PathBuf};

fn main() {
    // set by cargo, build scripts should use this directory for output files
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // set by cargo's artifact dependency feature, see
    // https://doc.rust-lang.org/nightly/cargo/reference/unstable.html#artifact-dependencies
    let kernel = PathBuf::from(std::env::var_os("CARGO_BIN_FILE_INIT_init").unwrap());

    let ramdisk = out_dir.join("ramdisk.tar");
    write_ramdisk(&ramdisk);

    // create an UEFI disk image (optional)
    let uefi_path = out_dir.join("uefi.img");
    bootloader::UefiBoot::new(&kernel)
        .set_ramdisk(&ramdisk)
        .create_disk_image(&uefi_path)
        .unwrap();

    // create a BIOS disk image
    let bios_path = out_dir.join("bios.img");
    bootloader::BiosBoot::new(&kernel)
        .set_ramdisk(&ramdisk)
        .create_disk_image(&bios_path)
        .unwrap();

    // pass the disk image paths as env variables to the
    println!("cargo:rustc-env=UEFI_PATH={}", uefi_path.display());
    println!("cargo:rustc-env=BIOS_PATH={}", bios_path.display());
}

/// Packs the programs of `PLANE9_USERBIN` (default `target/userbin`) into a `ustar` archive.
fn write_ramdisk(out: &Path) {
    println!("cargo:rerun-if-env-changed=PLANE9_USERBIN");
    let dir = std::env::var_os("PLANE9_USERBIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/userbin"));
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut programs: Vec<_> = match fs::read_dir(&dir) {
        Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
        Err(_) => {
            println!("cargo:warning=userbin dir not found, the ramdisk is empty");
            Vec::new()
        }
    };
    programs.sort();

    let mut archive = tar::Builder::new(File::create(out).unwrap());
    for path in programs {
        let data = fs::read(&path).unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        archive
            .append_data(&mut header, path.file_name().unwrap(), data.as_slice())
            .unwrap();
    }
    archive.finish().unwrap();
}
