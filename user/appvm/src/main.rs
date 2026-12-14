//! Runtime de apps do SORAOS Core como **processo de ring 3** (C5d-2).
//!
//! O kernel carrega este ELF (PIE) num processo, entrega pela syscall
//! `input_read` o manifesto + fuel + `.wasm` (formato `sora_appvm::wire`),
//! e este programa executa o app com o `sora-appvm` e devolve o resultado
//! pela syscall `result`. Um bug no wasmi agora derruba só este processo.

#![no_std]
#![no_main]

extern crate alloc;

mod heap;
mod platform;
mod sys;
#[cfg(feature = "aot")]
#[path = "../../aot/src/platform.rs"]
mod wasmtime_platform;

use alloc::vec;

use sora_appvm::LoadError;
use sora_appvm::wire::{self, Outcome};
use sora_host_common::Manifest;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    main()
}

fn main() -> ! {
    let started = sys::ticks();

    let mut input = vec![0u8; sys::input_len()];
    let read = sys::input_read(&mut input);
    input.truncate(read);

    let result = match wire::decode_input(&input) {
        Some(inp) => match Manifest::parse(inp.manifest_toml) {
            Ok(manifest) => {
                let platform = platform::Syscalls { args: inp.args, cwd: inp.cwd };
                sora_appvm::run_with(&manifest, inp.wasm, inp.fuel, platform).0
            }
            Err(_) => Err(LoadError::Invalid("manifesto inválido".into())),
        },
        None => Err(LoadError::Invalid("entrada do kernel malformada".into())),
    };
    drop(input);

    let outcome = Outcome {
        result,
        started,
        finished: sys::ticks(),
        ring: sys::current_ring(),
    };
    sys::result(&wire::encode_outcome(&outcome));
    sys::exit(0)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Sem alocar: o heap pode ser a causa do pânico.
    let mut buf = sys::FixedBuf::<256>::new();
    let _ = core::fmt::write(&mut buf, format_args!("pânico no runtime: {info}"));
    sys::log(buf.as_bytes());
    sys::exit(-1)
}
