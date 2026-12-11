use crate::{
    shell::{fail, io::Status},
    task, time,
};

/// Sleeps for the sum of its arguments, each a number with an optional fraction and an
/// optional `s`, `m`, `h` or `d` suffix.
pub fn sleep(args: &[&str]) -> Status {
    if args.is_empty() {
        fail!("sleep: missing operand");
    }
    let mut total: u64 = 0;
    for arg in args {
        let Some(ms) = millis(arg) else {
            fail!("sleep: invalid time interval '{}'", arg);
        };
        total = total.saturating_add(ms);
    }
    task::sleep(total.saturating_mul(time::TICKS_PER_SECOND) / 1000);
    Ok(())
}

fn millis(arg: &str) -> Option<u64> {
    let (number, unit) = match arg.as_bytes().last()? {
        b's' => (&arg[..arg.len() - 1], 1),
        b'm' => (&arg[..arg.len() - 1], 60),
        b'h' => (&arg[..arg.len() - 1], 3600),
        b'd' => (&arg[..arg.len() - 1], 86400),
        _ => (arg, 1),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(fraction) {
        return None;
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    // Milliseconds are the finest the timer goes.
    let mut frac_ms = 0;
    for (i, b) in fraction.bytes().take(3).enumerate() {
        frac_ms += u64::from(b - b'0') * [100, 10, 1][i];
    }
    Some(
        whole
            .saturating_mul(1000)
            .saturating_add(frac_ms)
            .saturating_mul(unit),
    )
}
