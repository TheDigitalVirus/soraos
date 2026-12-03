//! Porta serial COM1 (saída de diagnóstico e dos gates).

use core::fmt::{self, Write};

use uart_16550::backend::PioBackend;
use uart_16550::{Config, Uart16550Tty};

static mut PORT: Option<Uart16550Tty<PioBackend>> = None;

pub fn init() {
    // SAFETY: chamado uma vez no início do boot, antes de qualquer interrupção
    // ou outro núcleo existir; 0x3F8 é a porta padrão de COM1.
    unsafe {
        let port = Uart16550Tty::new_port(0x3F8, Config::default())
            .expect("configuração válida para COM1");
        *core::ptr::addr_of_mut!(PORT) = Some(port);
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    // SAFETY: fase C0 é monoprocessador e sem interrupções habilitadas.
    // Na fase C2 isto vira um spinlock com interrupções desabilitadas.
    unsafe {
        if let Some(port) = (*core::ptr::addr_of_mut!(PORT)).as_mut() {
            let _ = port.write_fmt(args);
        }
    }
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
