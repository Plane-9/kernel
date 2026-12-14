
#![no_std]
#![no_main]

extern crate alloc;

use plane9::{
    entry, env, println,
    sys::{exit, sleep},
};

entry!(main);

fn main() {
    let mut total_ms: u64 = 0;
    let mut found = false;

    for arg in env::args().skip(1) {
        if arg == "--help" || arg == "-h" {
            println!(
                "Usage: sleep NUMBER[SUFFIX]...\n\
                 Pause for the specified duration.\n\n\
                 SUFFIX may be:\n\
                   s    seconds (default)\n\
                   m    minutes\n\
                   h    hours\n\
                   d    days\n\
                   ms   milliseconds"
            );
            exit(0);
        }

        if arg == "--version" {
            println!("sleep 1.0.0");
            exit(0);
        }

        match parse_duration(arg) {
            Some(ms) => {
                total_ms = match total_ms.checked_add(ms) {
                    Some(value) => value,
                    None => {
                        println!("sleep: duration is too large");
                        exit(2);
                    }
                };

                found = true;
            }

            None => {
                println!("sleep: invalid time interval '{}'", arg);
                exit(1);
            }
        }
    }

    if !found {
        println!("sleep: missing operand");
        exit(1);
    }

    sleep(total_ms);
}

/// Parse a duration into milliseconds.
fn parse_duration(value: &str) -> Option<u64> {
    let (number, multiplier) = if let Some(number) = value.strip_suffix("ms") {
        (number, 1u64)
    } else if let Some(number) = value.strip_suffix('s') {
        (number, 1_000)
    } else if let Some(number) = value.strip_suffix('m') {
        (number, 60_000)
    } else if let Some(number) = value.strip_suffix('h') {
        (number, 3_600_000)
    } else if let Some(number) = value.strip_suffix('d') {
        (number, 86_400_000)
    } else {
        (value, 1_000)
    };

    let (whole, fraction) = match number.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (number, None),
    };

    if whole.is_empty() && fraction.is_none() {
        return None;
    }

    if !whole.bytes().all(|b| b.is_ascii_digit()) && !whole.is_empty() {
        return None;
    }

    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<u64>().ok()?
    };

    let mut milliseconds = whole.checked_mul(multiplier)?;

    if let Some(fraction) = fraction {
        if fraction.is_empty()
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }

        // Convert the fractional part to milliseconds.
        // Keep at most three decimal places.
        let mut fractional_ms = 0u64;
        let mut place = multiplier / 10;

        for byte in fraction.bytes().take(3) {
            fractional_ms = fractional_ms.checked_add(
                ((byte - b'0') as u64).checked_mul(place)?
            )?;

            place /= 10;
        }

        milliseconds = milliseconds.checked_add(fractional_ms)?;
    }

    Some(milliseconds)
}
