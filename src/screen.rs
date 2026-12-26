// SPDX-License-Identifier: MPL-2.0

//! The size of the screen of the host.

use std::fs;
use std::path::Path;

/// Room for the title bar and the menu of the window, and for a panel of the desktop.
const BORDERS: u32 = 100;

/// Rounds `width` down to a multiple of 8. QEMU does so without telling the firmware, which
/// then draws lines of the wrong length and garbles the picture.
pub fn supported_width(width: u32) -> u32 {
    width & !7
}

/// Returns the largest size for the guest whose window fits the smallest screen.
pub fn window_size() -> Option<(u32, u32)> {
    let (width, height) = fs::read_dir("/sys/class/drm")
        .ok()?
        .filter_map(|entry| screen_size(&entry.ok()?.path()))
        .min()?;
    Some((width, height.checked_sub(BORDERS)?))
}

/// Reads the preferred mode, which comes first.
fn screen_size(connector: &Path) -> Option<(u32, u32)> {
    let status = fs::read_to_string(connector.join("status")).ok()?;
    if status.trim() != "connected" {
        return None;
    }
    let modes = fs::read_to_string(connector.join("modes")).ok()?;
    parse_mode(modes.lines().next()?)
}

/// Parses a mode such as `1920x1080`, or `1920x1080i` if interlaced.
fn parse_mode(mode: &str) -> Option<(u32, u32)> {
    let (width, height) = mode.trim_end_matches('i').split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_the_width_down() {
        assert_eq!(supported_width(1366), 1360);
        assert_eq!(supported_width(1920), 1920);
    }

    #[test]
    fn parses_modes() {
        assert_eq!(parse_mode("1366x768"), Some((1366, 768)));
        assert_eq!(parse_mode("1920x1080i"), Some((1920, 1080)));
        assert_eq!(parse_mode("auto"), None);
    }
}
