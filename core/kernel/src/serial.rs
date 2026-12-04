//! Porta serial COM1 (saída de diagnóstico e dos gates).
//!
//! `kprint!`/`kprintln!` escrevem na serial e, se existir, no console do
//! framebuffer. Seguro para usar dentro de handlers de interrupção.

use core::fmt::{self, Write};

use spin::Mutex;
use uart_16550::backend::PioBackend;
use uart_16550::{Config, Uart16550Tty};
use x86_64::instructions::interrupts::without_interrupts;

static PORT: Mutex<Option<Uart16550Tty<PioBackend>>> = Mutex::new(None);

pub fn init() {
    // SAFETY: 0x3F8 é a porta padrão de COM1; chamado uma vez no boot.
    // Muitos PCs (quase todo notebook) não têm COM1: aí a serial fica
    // desligada e a saída vai só para o framebuffer (C11a).
    let port = unsafe { Uart16550Tty::new_port(0x3F8, Config::default()) };
    *PORT.lock() = port.ok();
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    // Interrupções desligadas enquanto o lock é mantido: um handler que
    // imprimisse no meio da escrita causaria deadlock.
    without_interrupts(|| {
        if let Some(port) = PORT.lock().as_mut() {
            let _ = port.write_fmt(args);
        }
        crate::drivers::fb::print(args);
    });
}

#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => ($crate::serial::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! kprintln {
    () => ($crate::kprint!("\n"));
    ($($arg:tt)*) => ($crate::kprint!("{}\n", format_args!($($arg)*)));
}

/// Libera o lock da serial à força. Só para o handler de pânico, que pode ter
/// interrompido uma escrita em andamento.
pub fn panic_unlock() {
    // SAFETY: chamado apenas no pânico, com interrupções desligadas; o código
    // que detinha o lock nunca mais vai rodar.
    unsafe { PORT.force_unlock() };
}
