# ABI de apps

## Estado: `sora:app@0.2.0` (marcos A0 + A1a)
Arquivo: `wit/sora-app/world.wit`. Mundos: `app` (mínimo) e `gui-app` (= `app` +
`surface` + `input`). Objetos do host por identificador `u32` (ADR-009).

| Interface | Função | Capability |
|---|---|---|
| `log` | `log(level, message)` | `log` |
| `host` | `get-info() -> info { edition, abi-version, app-name }` | — |
| `surface` | `create(title, w, h) -> result<u32, string>` | `gfx` |
| `surface` | `present(id, pixels: list<u8>, damage: list<rect>) -> result<_, string>` | `gfx` |
| `surface` | `destroy(id)` | `gfx` |
| `input` | `poll() -> option<event { kind, surface, code, x, y }>` | `input` |
| export | `run() -> result<_, string>` | — |

Sem WASI ainda (ADR-007): apps compilam para `wasm32-unknown-unknown`.
Regras de `surface` (iguais nas duas edições): dimensões 1..=8192, até 16
superfícies vivas, `present` com exatamente `w*h*4` bytes BGRA8, dano dentro
da superfície; violações são `err`, não trap. Sem capability = trap.

## Manifesto (`app.toml`)
```toml
name = "hello"
version = "0.1.0"
abi = "0.2.0"          # major.minor precisa bater com o host (fase 0.x)
capabilities = ["log", "gfx", "input"]   # conforme o que o app usa
capabilities = ["log"]
```
Parser em `host-common/src/manifest.rs` (subconjunto de TOML, sem deps, `no_std`).
Campo desconhecido ou capability desconhecida = erro.

## Implementações da ABI
| Edição | Onde | Como |
|---|---|---|
| Linux | `linux/sorad` | wasmtime + `bindgen!` do mundo `gui-app`; gráficos headless (A1a) |
| Core | `core/appvm` (crate `sora-appvm`, `no_std`) | wasmi; extrai o módulo principal do componente e implementa a ABI canônica à mão (ADR-008). `log`, `host`, `surface`, `input`; gráficos e entrada via trait `Platform` (`Syscalls` no ring 3, `Headless` nos testes) |

ABI canônica usada pelo `appvm` (A0):
- `log(level: i32, ptr: i32, len: i32)`
- `get-info(retptr: i32)` → record em `retptr`: `edition u8 @0`, `abi ptr/len @4/@8`,
  `app-name ptr/len @12/@16`; strings alocadas no app via `cabi_realloc(0,0,1,len)`.
- `run() -> i32` (ponteiro): `disc u8 @0` (0 ok, 1 err), `err ptr/len @4/@8`;
  depois chama `cabi_post_run` se existir.
- Limites: fuel por execução, memória linear ≤ 64 MiB, strings ≤ 64 KiB.
- No kernel, cada app roda num **processo de ring 3** que executa o runtime
  `/sys/bin/appvm` (C5d-2). Protocolo kernel ↔ runtime: `sora_appvm::wire`.

## Como adicionar uma interface/capability
1. WIT em `wit/` (nova interface ou nova versão do pacote).
2. Variante em `host-common::Capability` (+ `parse`/`as_str`).
3. Apps de teste em `conformance/<marco>/` + teste no `sorad`.
4. Implementar no `sorad` **e** no `core/appvm` (ABI canônica à mão), com o
   mesmo caso de conformance nos testes dos dois e no gate `CONF <marco>`.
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
| A1a | `surface` + `input` (ABI 0.2.0), SDK, `apps/gradient`, conformance A1 no Linux ✅ |
| A1b | `surface`/`input` no Core (`appvm` + compositor C6), `CONF a1` — implementada |
| A1c | WASI cli/clocks/random |
| A2 | shell/editor portados do MOROS |
| A3 | `sora:storage` (discos brutos, só com capability) + apps de resgate |
| A4 | `sora:ipc` + desktop shell em WASM |
| A5 | `wasi:webgpu` (subset) |
