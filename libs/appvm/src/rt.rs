//! Camada de compatibilidade entre os dois motores WASM do runtime.
//!
//! O código do `sora-appvm` é escrito contra a API do wasmi, que é (de propósito) quase igual à do
//! wasmtime. Esta camada reexporta os tipos do motor escolhido pela feature `aot`:
//! - sem `aot`: **wasmi** (interpretador; carrega `.wasm`);
//! - com `aot`: **wasmtime** sem `std` (W1b; carrega `.cwasm` compilado antes pelo `xtask`).

use alloc::string::ToString;

#[cfg(not(feature = "aot"))]
pub use wasmi::{
    Caller, Engine, Error, Extern, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};
#[cfg(feature = "aot")]
pub use wasmtime::{
    Caller, Engine, Error, Extern, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};

/// Erro de host com mensagem (o que o código chamava de `wasmi::Error::new`).
pub fn err(msg: impl core::fmt::Display) -> Error {
    #[cfg(not(feature = "aot"))]
    return Error::new(msg.to_string());
    #[cfg(feature = "aot")]
    return Error::msg(msg.to_string());
}

/// Motor com combustível ligado.
pub fn engine() -> Result<Engine, Error> {
    #[cfg(not(feature = "aot"))]
    {
        let mut config = wasmi::Config::default();
        config.consume_fuel(true);
        Ok(Engine::new(&config))
    }
    #[cfg(feature = "aot")]
    {
        // A mesma configuração que o `xtask` usou para compilar o `.cwasm`.
        Engine::new(&sora_aotcfg::config())
    }
}

/// Carrega o código do app: `.wasm` (módulo core) no wasmi; `.cwasm` no wasmtime.
pub fn load_module(engine: &Engine, code: &[u8]) -> Result<Module, Error> {
    #[cfg(not(feature = "aot"))]
    {
        let module = crate::main_module(code).map_err(|e| err(alloc::format!("{e:?}")))?;
        Module::new(engine, module)
    }
    #[cfg(feature = "aot")]
    {
        // SAFETY: o `.cwasm` é código nativo. O kernel só o entrega quando vem da `sysimg` assinada
        // (`apps::load` ignora `.cwasm` fora de `/sys`), compilado pelo `xtask` com esta configuração.
        #[allow(unsafe_code)]
        unsafe {
            Module::deserialize(engine, code)
        }
    }
}

pub fn instantiate<T>(
    linker: &Linker<T>,
    store: &mut Store<T>,
    module: &Module,
) -> Result<Instance, Error> {
    #[cfg(not(feature = "aot"))]
    return linker.instantiate_and_start(store, module);
    #[cfg(feature = "aot")]
    return linker.instantiate(store, module);
}

/// O erro é de combustível esgotado?
pub fn is_out_of_fuel(e: &Error) -> bool {
    #[cfg(not(feature = "aot"))]
    return e.as_trap_code() == Some(wasmi::TrapCode::OutOfFuel);
    #[cfg(feature = "aot")]
    return e.downcast_ref::<wasmtime::Trap>() == Some(&wasmtime::Trap::OutOfFuel);
}
