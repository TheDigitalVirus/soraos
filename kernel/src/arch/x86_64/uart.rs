//! The console UART: a 16550 at COM1, port I/O. Output only so far; input and the interrupts
//! come with the interrupt controller.

use core::arch::asm;

const COM1: u16 = 0x3f8;
const DATA: u16 = 0;
/// Interrupt enable register (the divisor's high byte while DLAB is set).
const IER: u16 = 1;
const FCR: u16 = 2;
const LCR: u16 = 3;
const MCR: u16 = 4;
const LSR: u16 = 5;
/// Line status: the transmit FIFO is empty.
const LSR_THRE: u8 = 1 << 5;

/// Transmit interrupt (FIFO empty), its bit in the interrupt enable register.
pub const INT_TX: u32 = 1 << 1;
pub const FIFO_DEPTH: usize = 16;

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

    pub fn imsc(&self) -> u32 {
        u32::from(self.read(IER))
    }

    pub fn set_imsc(&self, imsc: u32) {
        self.write(IER, imsc as u8);
    }

    pub fn enable_rx(&self, _imsc: u32) -> u32 {
        missing!("UART input")
    }

    pub fn read_byte(&self) -> Option<u8> {
        missing!("UART input")
    }

    pub fn ack_rx(&self) {
        missing!("UART input")
    }

    pub fn tx_empty(&self) -> bool {
        self.read(LSR) & LSR_THRE != 0
    }

    pub fn tx_irq_pending(&self) -> bool {
        missing!("UART interrupts")
    }

    pub fn tx_irq_latched(&self) -> bool {
        missing!("UART interrupts")
    }

    pub fn clear_tx_irq(&self) {
        missing!("UART interrupts")
    }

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
