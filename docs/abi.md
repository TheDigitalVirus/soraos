# ABI de apps

## Estado: `sora:app@0.1.0` (marco A0)
Arquivo: `wit/sora-app/world.wit`.

| Interface | Função | Capability |
|---|---|---|
| `sora:app/log` | `log(level, message)` | `log` |
| `sora:app/host` | `get-info() -> info { edition, abi-version, app-name }` | — |
| export | `run() -> result<_, string>` | — |

A0 não usa WASI (ADR-007): apps compilam para `wasm32-unknown-unknown`.

## Manifesto (`app.toml`)
```toml
name = "hello"
version = "0.1.0"
abi = "0.1.0"          # major.minor precisa bater com o host (fase 0.x)
capabilities = ["log"]
```
Parser em `host-common/src/manifest.rs` (subconjunto de TOML, sem deps, `no_std`).
Campo desconhecido ou capability desconhecida = erro.

## Como adicionar uma interface/capability
1. WIT em `wit/` (nova interface ou nova versão do pacote).
2. Variante em `host-common::Capability` (+ `parse`/`as_str`).
3. Apps de teste em `conformance/<marco>/` + teste no `sorad`.
4. Implementar no `sorad` **e** no Core (ou registrar em `STATUS.md` que o Core
   ainda não tem, com gate `CONF <marco>` pendente).
5. Wrappers no `sora-sdk`.

## Escrevendo um app
```rust
use sora_sdk::{App, log};
struct Hello;
impl App for Hello {
    fn run() -> Result<(), String> { log::info("olá"); Ok(()) }
}
sora_sdk::export_app!(Hello);
```
`Cargo.toml` com `crate-type = ["cdylib"]`. Build: `cargo xtask app <nome>`.

## Roadmap da ABI
| Marco | Conteúdo |
|---|---|
| A1 | `sora:gfx` (superfície 2D + present), `sora:input`, WASI cli/clocks/random |
| A2 | shell/editor portados do MOROS |
| A3 | `sora:storage` (discos brutos, só com capability) + apps de resgate |
| A4 | `sora:ipc` + desktop shell em WASM |
| A5 | `wasi:webgpu` (subset) |
