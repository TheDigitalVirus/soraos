//! The console UART: a 16550 at COM1, port I/O, interrupting on ISA line 4.

use core::arch::asm;

use super::irqchip;
use crate::dtb::{IrqSpec, Trigger};

const COM1: u16 = 0x3f8;
const DATA: u16 = 0;
/// Interrupt enable register (the divisor's high byte while DLAB is set).
const IER: u16 = 1;
const FCR: u16 = 2;
const LCR: u16 = 3;
const MCR: u16 = 4;
const LSR: u16 = 5;
/// Line status: a received byte waits.
const LSR_DR: u8 = 1 << 0;
/// Line status: the transmit FIFO is empty.
const LSR_THRE: u8 = 1 << 5;
/// Received-data interrupt (and, with the FIFOs, its time-out), in the enable register.
const INT_RX: u32 = 1 << 0;
/// The ISA line COM1 interrupts on.
const COM1_IRQ: usize = 4;

/// Transmit interrupt (FIFO empty), its bit in the interrupt enable register.
pub const INT_TX: u32 = 1 << 1;
pub const FIFO_DEPTH: usize = 16;

/// The interrupt of the console UART (`None` before the interrupt controller is up).
pub fn interrupt() -> Option<IrqSpec> {
    irqchip::is_ready().then(|| IrqSpec {
        intid: irqchip::isa_intid(COM1_IRQ),
        trigger: Trigger::Edge,
    })
}

#[derive(Clone, Copy)]
pub struct Uart {
    port: u16,
}

impl Uart {
    /// The machine's first serial port.
    pub fn com1() -> Self {
        Uart { port: COM1 }
    }

    /// What [`Uart::from_token`] takes to rebuild this UART (never 0).
    pub fn token(&self) -> usize {
        usize::from(self.port)
    }

    /// # Safety
    /// `token` comes from [`Uart::token`].
    pub unsafe fn from_token(token: usize) -> Self {
        Uart { port: token as u16 }
    }

    fn write(&self, reg: u16, v: u8) {
        // SAFETY: the port belongs to the console.
        unsafe { asm!("out dx, al", in("dx") self.port + reg, in("al") v, options(nostack)) };
    }

    fn read(&self, reg: u16) -> u8 {
        let v: u8;
        // SAFETY: as above.
        unsafe { asm!("in al, dx", out("al") v, in("dx") self.port + reg, options(nostack)) };
        v
    }

    /// 115200 8N1, FIFOs on, interrupts off.
    pub fn init(&self) {
        self.write(IER, 0x00);
        self.write(LCR, 0x80);
        self.write(DATA, 0x01);
        self.write(IER, 0x00);
        self.write(LCR, 0x03);
        self.write(FCR, 0xc7);
        self.write(MCR, 0x0b);
    }

    /// The interrupt enable register (the console keeps a copy, so changing it costs one
    /// write).
    pub fn imsc(&self) -> u32 {
        u32::from(self.read(IER))
    }

    /// The I/O APIC takes this line on its rising edge, and the line stays high while any
    /// cause is pending: a byte that arrives while the transmit cause holds it high would
    /// raise no edge of its own. So the line is dropped (everything masked) before the new mask
    /// is written, which raises it again for whatever is still pending.
    pub fn set_imsc(&self, imsc: u32) {
        self.write(IER, 0);
        self.write(IER, imsc as u8);
    }

    /// Enables the receiver's interrupt; returns the new interrupt mask. (The interrupt line
    /// reaches the I/O APIC through `MCR.OUT2`, set by [`Uart::init`].)
    pub fn enable_rx(&self, imsc: u32) -> u32 {
        let imsc = imsc | INT_RX;
        self.set_imsc(imsc);
        imsc
    }

    /// Next received byte, if any.
    pub fn read_byte(&self) -> Option<u8> {
        let lsr = self.read(LSR);
        // All ones: no UART at this port (a machine without COM1 must not look like endless
        // input).
        (lsr != 0xff && lsr & LSR_DR != 0).then(|| self.read(DATA))
    }

    /// Nothing to do: the receive interrupt falls when the FIFO is read.
    pub fn ack_rx(&self) {}

    pub fn tx_empty(&self) -> bool {
        self.read(LSR) & LSR_THRE != 0
    }

    /// Should the transmit side of the interrupt be served: it is enabled and the FIFO is
    /// empty. (The 16550 has no masked status register, and reading IIR would consume the
    /// cause; the line's state is what matters.)
    pub fn tx_irq_pending(&self) -> bool {
        self.imsc() & INT_TX != 0 && self.tx_empty()
    }

    /// Unmasking the transmit interrupt with the FIFO empty raises it at once, and with bytes
    /// in the FIFO it comes when they are gone: either way it comes.
    pub fn tx_irq_latched(&self) -> bool {
        true
    }

    /// Nothing latched to clear: the cause is the empty FIFO itself.
    pub fn clear_tx_irq(&self) {}

    /// Writes `b` (at most [`FIFO_DEPTH`] bytes) into an empty FIFO.
    pub fn write_fifo(&self, b: &[u8]) {
        debug_assert!(b.len() <= FIFO_DEPTH);
        #[cfg(feature = "selftest")]
        crate::console::tap(b);
        for &c in b {
            self.write(DATA, c);
        }
    }

    /// Writes `s` (LF -> CRLF), polling: the panic path, which owns nothing. A bounded wait, so
    /// a machine without COM1 cannot hang it.
    pub fn write_bytes(&self, s: &[u8]) {
        let put = |c: u8| {
            let mut spins = 0u32;
            while !self.tx_empty() && spins < 100_000 {
                spins += 1;
            }
            self.write(DATA, c);
        };
        for &b in s {
            if b == b'\n' {
                put(b'\r');
            }
            put(b);
        }
    }
}

impl core::fmt::Write for Uart {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_bytes(s.as_bytes());
        Ok(())
    }
}
