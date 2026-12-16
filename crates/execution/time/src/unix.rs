use crate::rtc::RtcTime;

/// Seconds since 1970-01-01 for a validated UTC date.
pub fn to_unix_time(time: RtcTime) -> u64 {
    let m = u64::from(time.month);
    let y = u64::from(time.year) - u64::from(m <= 2);
    let era = y / 400;
    let yoe = y % 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + u64::from(time.day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    days * 86_400
        + u64::from(time.hour) * 3_600
        + u64::from(time.minute) * 60
        + u64::from(time.second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> u64 {
        to_unix_time(RtcTime {
            second,
            minute,
            hour,
            day,
            month,
            year,
        })
    }

    #[test]
    fn known_dates() {
        assert_eq!(unix(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(unix(2000, 1, 1, 0, 0, 0), 946_684_800);
        assert_eq!(unix(2000, 2, 29, 0, 0, 0), 951_782_400);
        assert_eq!(unix(2024, 3, 1, 0, 0, 0), 1_709_251_200);
        assert_eq!(unix(2038, 1, 19, 3, 14, 8), 2_147_483_648);
    }
}
