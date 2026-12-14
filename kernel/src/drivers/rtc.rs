//! RTC do CMOS (portas 0x70/0x71): data e hora no boot, em UTC.
//!
//! No QEMU o RTC segue o relógio do host em UTC (`-rtc base=utc`, o padrão).
//! Lê duas vezes até dar igual (evita pegar a virada de um segundo) e trata
//! BCD/binário e 12/24 h pelo registrador B.

use sora_host_common::wasi::unix_seconds;
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::instructions::port::Port;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Raw {
    sec: u8,
    min: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    century: u8,
}

fn reg(r: u8) -> u8 {
    let mut addr = Port::<u8>::new(0x70);
    let mut data = Port::<u8>::new(0x71);
    // SAFETY: portas padrão do CMOS; bit 7 = NMI desligada durante o acesso.
    unsafe {
        addr.write(0x80 | r);
        data.read()
    }
}

fn updating() -> bool {
    reg(0x0A) & 0x80 != 0
}

fn read_raw() -> Raw {
    while updating() {
        core::hint::spin_loop();
    }
    Raw {
        sec: reg(0x00),
        min: reg(0x02),
        hour: reg(0x04),
        day: reg(0x07),
        month: reg(0x08),
        year: reg(0x09),
        // Registrador de século do ACPI (FADT) no QEMU/PCs comuns.
        century: reg(0x32),
    }
}

/// Segundos desde 1970-01-01 UTC, ou `None` se o RTC devolver lixo.
pub fn read_unix() -> Option<u64> {
    without_interrupts(|| {
        let mut a = read_raw();
        loop {
            let b = read_raw();
            if a == b {
                break;
            }
            a = b;
        }
        let status_b = reg(0x0B);
        let bcd = status_b & 0x04 == 0;
        let h24 = status_b & 0x02 != 0;
        let conv = |v: u8| if bcd { (v & 0x0F) + (v >> 4) * 10 } else { v };

        let pm = a.hour & 0x80 != 0;
        let mut hour = conv(a.hour & 0x7F);
        if !h24 {
            hour %= 12;
            if pm {
                hour += 12;
            }
        }
        let century = match conv(a.century) {
            c @ 19..=21 => c as i64,
            _ => 20,
        };
        let year = century * 100 + conv(a.year) as i64;
        let (month, day) = (conv(a.month) as u32, conv(a.day) as u32);
        let (min, sec) = (conv(a.min) as u32, conv(a.sec) as u32);
        let valid = (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && hour < 24
            && min < 60
            && sec < 61;
        valid
            .then(|| unix_seconds(year, month, day, hour as u32, min, sec))
            .filter(|&s| s > 0)
            .map(|s| s as u64)
    })
}
