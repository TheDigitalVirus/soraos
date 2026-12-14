//! Sonda da W1: o wasmtime sem `std`, em ring 3, carrega um `.cwasm` compilado antes (AOT) e o
//! executa. A entrada do processo é o `.cwasm`; o resultado é um texto para o gate do kernel.

#![no_std]
#![no_main]

extern crate alloc;

mod heap;
mod platform;
mod sys;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use wasmtime::{Engine, Instance, Module, Store, Trap};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut input = vec![0u8; sys::input_len()];
    let n = sys::input_read(&mut input);
    input.truncate(n);
    let report = run(&input);
    let text = format!("ring={} {report}", sys::current_ring());
    sys::result(text.as_bytes());
    sys::exit(0)
}

fn trap_of<T>(r: Result<T, wasmtime::Error>) -> String {
    match r {
        Ok(_) => "sem trap".into(),
        Err(e) => match e.downcast_ref::<Trap>() {
            Some(t) => format!("{t:?}"),
            None => format!("erro: {e}"),
        },
    }
}

fn run(cwasm: &[u8]) -> String {
    let config = sora_aotcfg::config();
    let engine = match Engine::new(&config) {
        Ok(e) => e,
        Err(e) => return format!("engine: {e}"),
    };
    // SAFETY: o `.cwasm` vem da sysimg assinada, gerado pelo xtask com a mesma configuração.
    let module = match unsafe { Module::deserialize(&engine, cwasm) } {
        Ok(m) => m,
        Err(e) => return format!("deserialize: {e}"),
    };
    let mut store = Store::new(&engine, ());
    let _ = store.set_fuel(u64::MAX / 2);
    let instance = match Instance::new(&mut store, &module, &[]) {
        Ok(i) => i,
        Err(e) => return format!("instance: {e}"),
    };
    let mut out = String::new();

    let fib = match instance.get_typed_func::<i32, i32>(&mut store, "fib") {
        Ok(f) => f,
        Err(e) => return format!("fib: {e}"),
    };
    let t0 = sys::clock_ns();
    let v = fib.call(&mut store, 30);
    let ns = sys::clock_ns() - t0;
    match v {
        Ok(v) => out.push_str(&format!("fib30={v} ns={ns}")),
        Err(e) => return format!("fib30 falhou: {e}"),
    }

    let div0 = instance.get_typed_func::<i32, i32>(&mut store, "div0");
    out.push_str(&format!(" div0={}", div0.map_or("ausente".into(), |f| trap_of(f.call(&mut store, 0)))));
    let unr = instance.get_typed_func::<(), ()>(&mut store, "unreachable");
    out.push_str(&format!(" unreachable={}", unr.map_or("ausente".into(), |f| trap_of(f.call(&mut store, ())))));
    let oob = instance.get_typed_func::<i32, i32>(&mut store, "oob");
    out.push_str(&format!(" oob={}", oob.map_or("ausente".into(), |f| trap_of(f.call(&mut store, 65536)))));
    // Depois de traps a instância continua utilizável.
    if let Ok(f) = instance.get_typed_func::<i32, i32>(&mut store, "fib") {
        out.push_str(&format!(" depois={:?}", f.call(&mut store, 10).ok()));
    }
    out
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Sem alocar: o heap pode ser a causa do pânico.
    struct Buf([u8; 256], usize);
    impl core::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let n = s.len().min(self.0.len() - self.1);
            self.0[self.1..self.1 + n].copy_from_slice(&s.as_bytes()[..n]);
            self.1 += n;
            Ok(())
        }
    }
    let mut b = Buf([0; 256], 0);
    let _ = core::fmt::write(&mut b, format_args!("pânico na sonda AOT: {info}"));
    sys::log(&b.0[..b.1]);
    sys::exit(-1)
}
