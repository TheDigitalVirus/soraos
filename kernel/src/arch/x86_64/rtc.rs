//! The PC's CMOS real-time clock (MC146818 and its successors), read once at boot: a read
//! costs a dozen port accesses and may have to wait out an update (up to 2 ms), so the
//! monotonic clock carries the time from there. The clock is taken to hold UTC, as QEMU sets
//! it; a PC that also runs Windows usually holds local time there.

use core::time::Duration;

use super::port::{inb, outb};
use crate::time::Instant;
use crate::warn;

const INDEX: u16 = 0x70;
const DATA: u16 = 0x71;

/// Status A: an update of the time registers is in progress. Status B: 24-hour mode, binary
/// (else BCD) values.
const UPDATING: u8 = 0x80;
const HOURS_24: u8 = 0x02;
const BINARY: u8 = 0x04;
/// In 12-hour mode, the hour register's top bit.
const PM: u8 = 0x80;

pub struct Clock;

impl Clock {
    pub fn name(&self) -> &'static str {
        "CMOS clock"
    }

    /// Not reread after boot (see the module).
    pub fn resample(&self) -> Option<u64> {
        None
    }
}

fn register(index: u8) -> u8 {
    // SAFETY: the CMOS index and data ports; bit 7 of the index stays clear (NMI enabled).
    unsafe {
        outb(INDEX, index);
        inb(DATA)
    }
}

/// Seconds, minutes, hours, day, month, year and status B, between two updates.
fn sample() -> Option<[u8; 7]> {
    let deadline = Instant::now() + Duration::from_millis(20);
    let mut last = None;
    while Instant::now() < deadline {
        if register(0x0a) & UPDATING != 0 {
            core::hint::spin_loop();
            continue;
        }
        let now = [0, 2, 4, 7, 8, 9, 0x0b].map(register);
        // The same twice in a row: no update ran in between.
        if last == Some(now) {
            return last;
        }
        last = Some(now);
    }
    None
}

/// The Unix time of a [`sample`], in either number format and either hour mode; `None` for
/// values that are no date (no clock behind the ports).
fn decode([sec, min, hour, day, month, year, status]: [u8; 7]) -> Option<u64> {
    let number = |v: u8| {
        if status & BINARY != 0 {
            Some(u64::from(v))
        } else if v >> 4 <= 9 && v & 0xf <= 9 {
            Some(u64::from((v >> 4) * 10 + (v & 0xf)))
        } else {
            None
        }
    };
    let (sec, min) = (number(sec)?, number(min)?);
    let (day, month, year) = (number(day)?, number(month)?, number(year)?);
    let hour = if status & HOURS_24 != 0 {
        number(hour)?
    } else {
        // 12 AM is 0 and 12 PM is 12.
        let h = number(hour & !PM)?;
        if !(1..=12).contains(&h) {
            return None;
        }
        h % 12 + if hour & PM != 0 { 12 } else { 0 }
    };
    let valid = sec < 60
        && min < 60
        && hour < 24
        && (1..=31).contains(&day)
        && (1..=12).contains(&month)
        && year < 100;
    valid.then(|| days_since_epoch(2000 + year, month, day) * 86_400 + hour * 3600 + min * 60 + sec)
}

/// Days from 1970-01-01 to a date of this century (Howard Hinnant's `days_from_civil`).
fn days_since_epoch(year: u64, month: u64, day: u64) -> u64 {
    // Years that start in March put the leap day last.
    let y = year - u64::from(month <= 2);
    let (era, yoe) = (y / 400, y % 400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The clock and the seconds it shows.
pub fn probe() -> Option<(Clock, u64)> {
    let secs = sample().and_then(decode);
    if secs.is_none() {
        warn!("rtc: no usable CMOS clock, wall clock unavailable");
    }
    secs.map(|s| (Clock, s))
}

crate::ktest!(
    fn cmos_formats_decode() {
        // 2023-11-14 22:13:20 as BCD 24-hour, binary 24-hour and BCD 12-hour.
        const AT: Option<u64> = Some(1_700_000_000);
        assert_eq!(decode([0x20, 0x13, 0x22, 0x14, 0x11, 0x23, 0x02]), AT);
        assert_eq!(decode([20, 13, 22, 14, 11, 23, 0x06]), AT);
        assert_eq!(decode([0x20, 0x13, 0x10 | PM, 0x14, 0x11, 0x23, 0x00]), AT);
        // 2000-02-29 00:00:00 ("12 AM").
        assert_eq!(
            decode([0, 0, 0x12, 0x29, 0x02, 0x00, 0x00]),
            Some(951_782_400)
        );
        // Ports that read all ones.
        assert_eq!(decode([0xff; 7]), None);
    }
);
