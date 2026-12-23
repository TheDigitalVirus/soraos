//! PL031 real-time clock (QEMU `virt` has one). It counts whole seconds since the Unix epoch
//! (QEMU seeds it with the host's UTC time).

use crate::mm::mmio::MmioRegion;
use crate::{dtb, info, mm, warn};

const RTCDR: usize = 0x000;
const RTCCR: usize = 0x00c;
const PERIPH_ID0: usize = 0xfe0;

pub struct Clock {
    regs: MmioRegion,
}

impl Clock {
    pub fn name(&self) -> &'static str {
        "PL031"
    }

    /// The seconds now (one register read).
    pub fn resample(&self) -> Option<u64> {
        Some(u64::from(self.regs.read32(RTCDR)))
    }
}

/// Finds and maps the PL031 the device tree names; returns it with the seconds it shows.
pub fn probe() -> Option<(Clock, u64)> {
    let fdt = dtb::try_get()?;
    let Some(node) = fdt.find_compatible("arm,pl031").next() else {
        info!("rtc: no PL031, wall clock unavailable");
        return None;
    };
    let Some((pa, len)) = node.reg().next() else {
        warn!("rtc: PL031 node without reg");
        return None;
    };
    let Ok(regs) = mm::ioremap(pa as usize, (len as usize).max(0x1000)) else {
        warn!("rtc: cannot map PL031 at {:#x}", pa);
        return None;
    };
    if regs.read32(PERIPH_ID0) & 0xff != 0x31 {
        warn!("rtc: device at {:#x} is not a PL031", pa);
        return None;
    }
    if regs.read32(RTCCR) & 1 == 0 {
        regs.write32(RTCCR, 1);
    }
    let secs = u64::from(regs.read32(RTCDR));
    Some((Clock { regs }, secs))
}
