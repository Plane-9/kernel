use x86_64::instructions::port::Port;

const CMOS_ADDRESS: u16 = 0x70;
const CMOS_DATA: u16 = 0x71;

/// Seconds, minutes, hours, day, month, year.
const TIME_REGISTERS: [u8; 6] = [0x00, 0x02, 0x04, 0x07, 0x08, 0x09];
const REG_STATUS_A: u8 = 0x0A;
const REG_STATUS_B: u8 = 0x0B;

const UPDATE_IN_PROGRESS: u8 = 0x80;
const BINARY_MODE: u8 = 0x04;
const HOUR_24: u8 = 0x02;
const PM: u8 = 0x80;

const MAX_POLLS: u32 = 100_000;
const MAX_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtcError {
    /// The update flag never cleared, or no two readings matched.
    Unstable,
    /// The registers do not hold a valid date and time.
    Invalid,
    /// Another `sync` is already reading the RTC.
    Busy,
}

pub struct Rtc {
    address: Port<u8>,
    data: Port<u8>,
}

impl Rtc {
    /// # Safety
    /// Nothing else may access the CMOS ports while this value is in use.
    pub const unsafe fn new() -> Self {
        Self {
            address: Port::new(CMOS_ADDRESS),
            data: Port::new(CMOS_DATA),
        }
    }

    fn read_register(&mut self, register: u8) -> u8 {
        // SAFETY: `new` guarantees exclusive access to the CMOS ports.
        unsafe {
            self.address.write(register);
            self.data.read()
        }
    }

    fn read_raw(&mut self) -> Result<[u8; 6], RtcError> {
        let mut polls = 0;
        while self.read_register(REG_STATUS_A) & UPDATE_IN_PROGRESS != 0 {
            polls += 1;
            if polls == MAX_POLLS {
                return Err(RtcError::Unstable);
            }
            core::hint::spin_loop();
        }
        Ok(TIME_REGISTERS.map(|register| self.read_register(register)))
    }

    /// Reads until two consecutive readings match, because an update can
    /// start in the middle of a reading.
    pub fn read(&mut self) -> Result<RtcTime, RtcError> {
        let mut previous = self.read_raw()?;
        for _ in 0..MAX_ATTEMPTS {
            let current = self.read_raw()?;
            if current == previous {
                return decode(current, self.read_register(REG_STATUS_B));
            }
            previous = current;
        }
        Err(RtcError::Unstable)
    }
}

fn decode(raw: [u8; 6], status_b: u8) -> Result<RtcTime, RtcError> {
    let [second, minute, hour, day, month, year] = raw;
    let pm = hour & PM != 0;

    let convert = |value: u8| {
        if status_b & BINARY_MODE != 0 {
            Ok(value)
        } else if value & 0x0F <= 9 && value >> 4 <= 9 {
            Ok((value >> 4) * 10 + (value & 0x0F))
        } else {
            Err(RtcError::Invalid)
        }
    };

    let second = convert(second)?;
    let minute = convert(minute)?;
    let mut hour = convert(hour & !PM)?;
    let day = convert(day)?;
    let month = convert(month)?;
    let year = convert(year)?;

    if status_b & HOUR_24 == 0 {
        if !(1..=12).contains(&hour) {
            return Err(RtcError::Invalid);
        }
        hour = hour % 12 + if pm { 12 } else { 0 };
    }

    // The century register is not standard, so assume 2000..=2099.
    if year > 99 {
        return Err(RtcError::Invalid);
    }
    let year = 2000 + u16::from(year);

    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        // Every fourth year is a leap year in 2000..=2099.
        2 if year % 4 == 0 => 29,
        2 => 28,
        _ => return Err(RtcError::Invalid),
    };

    if second > 59 || minute > 59 || hour > 23 || day == 0 || day > days_in_month {
        return Err(RtcError::Invalid);
    }

    Ok(RtcTime {
        second,
        minute,
        hour,
        day,
        month,
        year,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtcTime {
    pub second: u8,
    pub minute: u8,
    pub hour: u8,
    pub day: u8,
    pub month: u8,
    pub year: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_bcd_24_hour() {
        let time = decode([0x45, 0x30, 0x23, 0x16, 0x12, 0x26], HOUR_24).unwrap();
        assert_eq!(
            (
                time.year,
                time.month,
                time.day,
                time.hour,
                time.minute,
                time.second
            ),
            (2026, 12, 16, 23, 30, 45)
        );
    }

    #[test]
    fn decodes_12_hour_edges() {
        let hour = |raw| decode([0, 0, raw, 1, 1, 0], 0).map(|t| t.hour);
        assert_eq!(hour(0x12), Ok(0)); // 12 AM
        assert_eq!(hour(0x92), Ok(12)); // 12 PM
        assert_eq!(hour(0x81), Ok(13)); // 1 PM
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(decode([0xFF; 6], HOUR_24), Err(RtcError::Invalid));
        assert_eq!(decode([0; 6], HOUR_24), Err(RtcError::Invalid));
        assert_eq!(
            decode([0, 0, 0, 0x29, 0x02, 0x26], HOUR_24),
            Err(RtcError::Invalid)
        );
    }
}
