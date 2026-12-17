//! Ponto de entrada e pânico.

/// Código de saída de um processo que entrou em pânico.
#[cfg(target_os = "none")]
const EXIT_PANIC: i64 = 101;

/// Declara o `_start` do processo. A função pode devolver `()`, `i64` ou `Result<(), E: Debug>`.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        // O kernel entra com `rsp` ≡ 8 (mod 16), como numa chamada normal.
        #[unsafe(no_mangle)]
        pub extern "C" fn _start() -> ! {
            $crate::process::exit($crate::process::Termination::code($main()))
        }
    };
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Sem alocar: o pânico pode ter vindo do próprio heap.
    let mut line = crate::io::FixedBuf::<512>::new();
    let _ = core::fmt::Write::write_fmt(&mut line, format_args!("{info}"));
    crate::io::log(line.as_str());
    crate::process::exit(EXIT_PANIC)
}
