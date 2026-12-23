//! Wall-clock time for `CLOCK_WALL`, from the machine's real-time clock (`arch::rtc`: the
//! PL031 on aarch64, the CMOS clock on a PC).
//!
//! The clock counts whole seconds. Sub-second resolution comes from the monotonic clock:
//! wall = monotonic + `offset`. Where reading the clock is cheap, every read also samples it
//! and nudges `offset` so the estimate stays inside the second it reports; starting from the
//! beginning of the first observed second, corrections only move it forward, so after a few
//! reads it converges to the true second boundary. Where it is not (CMOS), the boot's sample
//! stands.
//!
//! Optional: without a clock [`wall_ns`] returns `None`.

use crate::arch::rtc::Clock;
use crate::sync::{Once, SpinLock};
use crate::{info, time};

const NS: i64 = 1_000_000_000;

struct Rtc {
    clock: Clock,
    /// Wall-clock ns minus monotonic ns.
    offset: SpinLock<i64>,
}

static RTC: Once<Rtc> = Once::new();

/// `LATE_INIT` stage: finds the clock and takes the first sample.
pub fn init() {
    let Some((clock, secs)) = crate::arch::rtc::probe() else {
        return;
    };
    let mono = time::now_ns() as i64;
    let (y, mo, d, h, mi, s) = civil(secs);
    info!(
        "rtc: {}, {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        clock.name(),
        y,
        mo,
        d,
        h,
        mi,
        s
    );
    let _ = RTC.set(Rtc {
        clock,
        offset: SpinLock::new(secs as i64 * NS - mono),
    });
}

/// Nanoseconds since the Unix epoch (UTC), or `None` without an RTC.
pub fn wall_ns() -> Option<u64> {
    let r = RTC.get()?;
    let mut off = r.offset.lock();
    let mono = time::now_ns() as i64;
    if let Some(secs) = r.clock.resample() {
        let lo = secs as i64 * NS;
        let hi = lo + NS - 1;
        let est = mono + *off;
        if est < lo {
            *off = lo - mono;
        } else if est > hi {
            *off = hi - mono;
        }
    }
    Some((mono + *off) as u64)
}

pub fn available() -> bool {
    RTC.get().is_some()
}

/// `(year, month, day, hour, minute, second)` of a Unix time (proleptic Gregorian, UTC).
pub fn civil(secs: u64) -> (u32, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's days_from_civil inverse.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y as u32,
        m as u32,
        d as u32,
        (rem / 3600) as u32,
        (rem / 60 % 60) as u32,
        (rem % 60) as u32,
    )
}

crate::ktest!(
    fn rtc_civil_and_wall_clock() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(civil(1_700_000_000), (2023, 11, 14, 22, 13, 20));
        assert_eq!(civil(4_102_444_799), (2099, 12, 31, 23, 59, 59));
        let Some(a) = wall_ns() else {
            crate::kprint!("  no RTC, skipped\n");
            return;
        };
        // After 2020-01-01 and before 2100.
        assert!(a > 1_577_836_800 * NS as u64 && a < 4_102_444_800 * NS as u64);
        crate::sched::sleep(core::time::Duration::from_millis(5));
        let b = wall_ns().unwrap();
        let d = b.saturating_sub(a);
        assert!(
            (4_000_000..1_100_000_000).contains(&d),
            "wall clock advanced {} ns in 5 ms",
            d
        );
    }
);
