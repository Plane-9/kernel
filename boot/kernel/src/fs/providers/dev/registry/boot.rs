use alloc::{sync::Arc, vec::Vec};

use crate::{
    drivers::fw_cfg,
    fs::{
        Permissions, Result,
        providers::dev::{Device, registry},
    },
    params,
};

const COMMANDS_FILE: &str = "opt/plane9/commands";

const FILES: &[&str] = &["params", "commands"];
const PARAMS: usize = 0;

/// `/dev/boot`: `params` holds the kernel parameters, and `commands` the ones that `testrun`
/// runs, one per line. Both are empty unless QEMU passes them.
struct Boot {
    commands: Vec<u8>,
}

impl Device for Boot {
    fn files(&self) -> Option<&'static [&'static str]> {
        Some(FILES)
    }

    fn read(&self, file: usize, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let content = match file {
            PARAMS => params::text().as_bytes(),
            _ => &self.commands,
        };
        let rest = content.get(offset as usize..).unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn perms(&self, _file: usize) -> Permissions {
        Permissions::from_octal(0o444)
    }
}

pub fn register() -> Result<()> {
    let commands = fw_cfg::read_file(COMMANDS_FILE).unwrap_or_default();
    registry::register("boot", Arc::new(Boot { commands }))?;
    Ok(())
}
